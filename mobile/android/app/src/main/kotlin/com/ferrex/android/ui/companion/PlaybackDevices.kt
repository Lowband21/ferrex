package com.ferrex.android.ui.companion

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexFeedbackHost
import com.ferrex.android.ui.components.FerrexStatusAction
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import kotlinx.coroutines.flow.StateFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.ferrex.android.core.di.AndroidConnectedPlaybackRoot
import com.ferrex.android.core.remote.*
import com.ferrex.android.ui.theme.ModernBrowseTheme as T
import com.ferrex.android.ui.theme.ModernBrowseTypography
import com.ferrex.remote.core.*
import com.ferrex.remote.core.Role as PlaybackRole

/** Only expose the live account and current player to the device picker.
 * The TV dialog and the two phone sheets share one set of commands. */
internal class DeviceConnection(
    val party: WatchParty,
    val roster: StateFlow<RosterSnapshot?>,
    val you: StateFlow<DeviceKey?>,
    val state: StateFlow<DeviceState?>,
    val followed: StateFlow<SessionId?>,
    val intent: StateFlow<IntentView?>,
    val activeMedia: () -> String?,
    val title: (Item) -> String?,
    val follow: (SessionId) -> Unit,
    val move: (SessionId, DeviceKey) -> Boolean,
    val control: (SessionId, Action) -> Unit,
    val confirm: () -> Unit,
    val cancel: () -> Unit,
) {
    var pin by mutableStateOf<PlaybackPin?>(null)
        private set
    var selectionVersion = 0L
        private set

    fun choosePlayback(value: PlaybackPin?) {
        selectionVersion++
        pin = value
    }

    fun expire(observed: PlaybackPin) {
        if (pin == observed) pin = null
    }

    constructor(root: AndroidConnectedPlaybackRoot) : this(
        root.remote.party, root.remote.roster.roster, root.remote.you, root.remote.state,
        root.remote.followed, root.remote.intents.view, { root.host.activeRoute?.logicalMediaId },
        { root.remoteMediaDisplay(it)?.title }, root.remote::follow, root.remote::move,
        root.remote::control, root.remote::confirm, root.remote::cancel,
    )
}

/** A press is bound to a particular source and destination. Membership, ownership
 * or content changes invalidate the choice. Playhead updates do not. */
internal data class DeviceOutput(val device: Device, val actions: DeviceControls, val section: Int)

internal fun RosterSnapshot.sourceDevice(
    you: DeviceKey, room: PartySnapshot?, local: Boolean,
    session: Session?, mediaId: String?, followed: SessionId?,
): Device? {
    val here = devices.firstOrNull { it.key == you }
    if (room != null) {
        return here?.takeIf { it.group()?.room == room.room }
    }
    if (local) {
        // Local controls may be on a different title from the mini-player.
        val current = session ?: return null
        val owner = followedLeader(current.id) ?: return null
        val advertised = owner.state.session ?: return null
        if (current.channel == null && localMoveSource(you, current, mediaId) == null) return null
        return owner.takeIf {
            it.key == you && it.presence == Presence.ONLINE && current.item.id == mediaId &&
                advertised.item == current.item && advertised.ownerRev == current.ownerRev &&
                current.role == PlaybackRole.LEADER && current.rendering != Rendering.LOADING
        }
    }
    return followedLeader(followed)?.takeIf { it.key.accountId == you.accountId && it.presence != Presence.OFFLINE }
}

internal fun RosterSnapshot.outputs(you: DeviceKey, source: Device?): List<DeviceOutput> =
    devices.asSequence().filter { it.key.accountId == you.accountId }.chunked(256).flatMap { page ->
        page.zip(playbackDeviceControls(you, source, page, false)) { device, controls ->
            val section = when {
                device.presence == Presence.OFFLINE -> 3
                controls.active -> 0
                controls.add != null || controls.moveGroup != null || controls.transfer != null -> 1
                device.eligibleFor(Kind.VIDEO) && device.state.session?.rendering != Rendering.LOADING -> 1
                else -> 2
            }
            DeviceOutput(device, controls, section)
        }
    }.sortedWith(compareBy<DeviceOutput> { it.section }.thenBy { it.device.key != you }
        .thenBy(String.CASE_INSENSITIVE_ORDER) { it.device.shownName }
        .thenBy { it.device.key.clientDeviceId }).toList()

private fun Session.identity() = DeviceSession(id, ownerRev, item.id)
private fun Device.group() = routing?.group
private val IntentView.transferring get() = (intent is Intent.Move || intent is Intent.Play) &&
    (status == Status.Accepted || status is Status.Confirm)

private fun Device.description(you: DeviceKey, active: Boolean, title: (Item) -> String?): String {
    val platform = if (key == you) "This device" else platformLabel(platform)
    val room = group()
    val now = state.session
    val detail = when {
        presence == Presence.OFFLINE -> offlineStatus(lastSeenUnixMs)
        presence == Presence.RECONNECTING -> "Reconnecting…"
        room != null -> listOfNotNull(
            if (!active) (room.title ?: "Watch party") else if (room.host) "Host" else null,
            room.health.label(),
        ).joinToString(" · ")
        now?.controlOnly == true -> now.rendering.label()
        now != null -> listOfNotNull(now.rendering.label(), if (active) null else title(now.item)).joinToString(" · ")
        !caps.video -> if (caps.audio) "Audio only" else "Video unavailable"
        !state.acceptsRemoteStart && this.platform == "ios" -> "Join from this device"
        !state.acceptsRemoteStart -> "Open Ferrex to enable playback"
        else -> "Ready"
    }
    return "$platform · $detail"
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun DeviceButton(label: String, glyph: String, modifier: Modifier = Modifier, target: String? = null,
    tv: Boolean = false, primary: Boolean = false, onClick: () -> Unit) {
    var focused by remember { mutableStateOf(false) }
    val reveal = remember { BringIntoViewRequester() }
    LaunchedEffect(focused) { if (focused) reveal.bringIntoView() }
    val ink = if (focused || primary) T.Canvas else T.Text
    val bg = when { focused -> T.Teal; primary -> T.PlayAction; else -> T.Text.copy(alpha = .095f) }
    Button(onClick, modifier.heightIn(min = if (tv) 46.dp else 48.dp).bringIntoViewRequester(reveal)
        .onFocusChanged { focused = it.isFocused }.semantics {
            if (target != null) contentDescription = "$label, $target"
        }, border = if (focused) BorderStroke(2.dp, T.Text) else null,
        contentPadding = PaddingValues(horizontal = if (tv) 15.dp else 12.dp, vertical = 8.dp),
        colors = ButtonDefaults.buttonColors(containerColor = bg, contentColor = ink),
        shape = RoundedCornerShape(12.dp)) {
        CompanionIcon(glyph, Modifier.size(if (tv) 19.dp else 17.dp), ink)
        Spacer(Modifier.width(6.dp))
        Text(label, fontWeight = FontWeight.SemiBold, fontSize = if (tv) 17.sp else 15.sp)
    }
}

@OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class)
@Composable
private fun Replacement(
    destination: String, title: String?, action: String, tv: Boolean,
    onCancel: () -> Unit, onReplace: () -> Unit,
) {
    val cancel = remember { FocusRequester() }
    AlertDialog(
        onDismissRequest = onCancel, containerColor = T.Drawer,
        title = { Text(if (title == null) "Playback changed" else "Replace playback?", color = T.Text) },
        text = {
            Text(if (title == null) "Choose the device again." else "This will stop $title on $destination.",
                Modifier.verticalScroll(rememberScrollState()), color = T.Muted)
        },
        dismissButton = {
            DeviceButton(if (title == null) "Close" else "Cancel", "close",
                Modifier.focusRequester(cancel).testTag("devices-cancel"), tv = tv, onClick = onCancel)
            val focused = LocalWindowInfo.current.isWindowFocused
            val input = LocalInputModeManager.current
            LaunchedEffect(focused, tv) {
                if (focused && tv) {
                    input.requestInputMode(InputMode.Keyboard)
                    withFrameNanos { }
                    cancel.requestFocus()
                }
            }
        },
        confirmButton = {
            if (title != null) DeviceButton(action, "check", Modifier.testTag("devices-confirm"),
                tv = tv, primary = true, onClick = onReplace)
        },
    )
}

/** Shared with TV. The player and the browser supply different source selection
 * rules, while the available actions always come from the same live roster. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PlaybackDevices(
    runtime: DeviceConnection, local: Boolean, tv: Boolean = false, showHeading: Boolean = !tv,
    originCurrent: () -> Boolean = { true },
    embedded: Boolean = false,
) {
    val roster by runtime.roster.collectAsState()
    val identity by runtime.you.collectAsState()
    val state by runtime.state.collectAsState()
    val followed by runtime.followed.collectAsState()
    val intent by runtime.intent.collectAsState()
    val party by runtime.party.state.collectAsState()
    val notice by runtime.party.notice.collectAsState()
    val you = identity
    val snapshot = roster
    val choices = remember(snapshot, you) {
        if (snapshot == null || you == null) emptyList() else snapshot.playbacks(you)
    }
    if (!embedded) ObservePlaybackSelection(runtime, you, snapshot, choices)
    // Reading the collected values here also observes changes that can
    // arrive before the next roster (e.g. the local renderer starting).
    val selected = if (you == null || snapshot == null) null else
        runtime.resolve(you, snapshot, local, choices, party.current, state?.session, followed)
    val rows = remember(you, roster, selected) {
        if (you == null) emptyList() else roster?.outputs(you, selected).orEmpty()
    }
    var expanded by remember(runtime, you) { mutableStateOf(false) }
    var details by remember(runtime, you) { mutableStateOf<DeviceKey?>(null) }
    var replacement by remember(runtime, you) { mutableStateOf<DeviceRoute?>(null) }
    var problem by remember(runtime, you) { mutableStateOf<String?>(null) }
    var explained by remember(runtime, local) { mutableStateOf(false) }
    val pending = intent?.takeIf { it.transferring }
    val busy = pending != null || party.routing != null || party.joining || party.reconnecting
    val changed = "Playback changed. Choose the device again."
    fun device(key: DeviceKey) = rows.firstOrNull { it.device.key == key }?.device
    fun title(item: Item) = runtime.title(item)
    fun valid() = originCurrent() && you != null && runtime.you.value == you &&
        runtime.intent.value?.transferring != true && runtime.party.state.value.run {
            !joining && !reconnecting && routing == null
        }

    fun live(key: DeviceKey): DeviceOutput? {
        val me = you ?: return null
        if (!valid()) return null
        val latest = runtime.roster.value ?: return null
        val source = runtime.resolve(me, latest, local)
        if (source?.key != selected?.key || source?.state?.session?.identity() != selected?.state?.session?.identity()) return null
        val target = latest.devices.firstOrNull { it.key == key && key.accountId == me.accountId } ?: return null
        return DeviceOutput(target, playbackDeviceControls(me, source, listOf(target), false).single(), 0)
    }

    fun route(value: DeviceRoute, confirmed: Boolean = false) {
        problem = null
        val actions = live(value.to)?.actions
        if (actions == null || value !in listOf(actions.add, actions.remove, actions.moveGroup)) {
            problem = changed
        } else if (!confirmed && value.replacing != null) {
            replacement = value
        } else {
            runtime.party.route(value)
        }
    }

    replacement?.let { value ->
        val target = device(value.to)
        val occupied = target?.state?.session?.takeIf { it.identity() == value.replacing && target.presence == Presence.ONLINE }
        Replacement(target?.shownName ?: "this device", occupied?.let { if (it.controlOnly) "current playback" else title(it.item) ?: "another video" },
            if (value.action == DeviceOperation.ADD) "Replace and add" else "Replace and move", tv,
            onCancel = { replacement = null }) {
            replacement = null
            route(value, confirmed = true)
        }
    }
    val moving = pending?.intent as? Intent.Move
    val confirm = pending?.status as? Status.Confirm
    fun cancel() { if (pending != null && runtime.intent.value?.id == pending.id) runtime.cancel() }
    // The phone root hosts ordinary playback confirmations for every sheet.
    if (tv && pending != null && moving != null && confirm != null) {
        val target = device(moving.to)
        val expected = remember(pending.id, confirm.replacing) {
            target?.state?.session?.takeIf { it.id == confirm.replacing }?.identity()
        }
        val occupied = target?.state?.session?.takeIf { !it.controlOnly && it.identity() == expected && target.presence == Presence.ONLINE }
        Replacement(target?.shownName ?: "this device", occupied?.let { title(it.item) ?: "another video" },
            "Replace and move", true, ::cancel) {
            val newest = runtime.roster.value?.devices?.firstOrNull { it.key == moving.to && it.presence == Presence.ONLINE }
            if (originCurrent() && runtime.intent.value == pending && occupied != null &&
                newest?.state?.session?.identity() == occupied.identity()) runtime.confirm() else cancel()
        }
    }

    // In the phone player the transport already names the current screen.
    // Keep the first destination and both actions in the opening viewport.
    val compact = !tv && androidx.compose.ui.platform.LocalConfiguration.current.screenHeightDp < 440
    val single = selected?.group() == null
    val separatePlayer = !tv && showHeading && (single || embedded)
    Column(Modifier.fillMaxWidth().testTag("remote-devices"), verticalArrangement = Arrangement.spacedBy(if (compact) 6.dp else 10.dp)) {
        if (showHeading) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(9.dp)) {
                CompanionIcon("devices", tint = T.Teal)
                Text("Devices", Modifier.semantics { heading() }, fontSize = 19.sp, color = T.Text, fontWeight = FontWeight.SemiBold)
            }
        }
        if (you != null && snapshot != null && (!embedded || !showHeading)) {
            PlaybackPicker(runtime, you, snapshot, choices, selected, !busy && replacement == null,
                tv = tv, current = ::valid) { problem = null }
        }
        if (tv || !embedded && (selected?.group() != null && !local || local && selected != null &&
                selected.key != you && (party.current == null || selected.group()?.room != party.current?.room)) ||
                embedded && !showHeading && selected != null) {
            PlaybackSummary(runtime, selected, party, busy, tv)
        }
        val message = when {
            party.routing != null -> party.routing?.let {
                val name = device(it.to)?.shownName ?: "device"
                when (it.action) {
                    DeviceOperation.MOVE -> "Moving to $name…"
                    DeviceOperation.ADD -> "Adding $name…"
                    DeviceOperation.REMOVE -> "Removing $name…"
                }
            }
            moving != null -> "Moving to ${device(moving.to)?.shownName ?: "device"}…"
            pending != null -> "Preparing playback…"
            party.joining && !party.reconnecting -> "Connecting…"
            problem != null -> problem
            tv && (intent?.status as? Status.Failed)?.reason?.let { it != FailedReason.Superseded } == true ->
                "Playback couldn’t move. Check that both screens are available."
            notice != null -> notice
            party.problem != null -> party.problem?.label()
            // The roster reconnects itself. Keep the per-device status and don't
            // announce each loss or repeat the usage tip when it comes back.
            party.reconnecting || you == null || roster == null || selected == null && local || explained -> null
            selected?.state?.session?.channel != null && rows.any { it.actions.transfer != null } ->
                "Move keeps your place in the channel."
            rows.any { it.device.key == you && !it.actions.active && it.device.group() != null } ->
                "Remove this device from its current group before adding it here."
            selected?.state?.session?.controlOnly == true && rows.none { it.actions.add != null } ->
                "Only compatible online screens can join this playback."
            selected != null && selected.group() != null && rows.any { it.actions.moveGroup != null } ->
                "Move switches playback from ${selected.shownName}. Other screens keep playing."
            selected != null && rows.any { it.actions.add != null && (it.actions.moveGroup != null || it.actions.transfer != null) } ->
                "Add to play together. Move to switch screens."
            rows.size == 1 -> "Open Ferrex on another device with the same account."
            else -> null
        }
        if (message != null) {
            val kind = when {
                pending != null -> FeedbackKind.Toast
                party.routing != null || party.joining && !party.reconnecting -> FeedbackKind.Progress
                problem != null || notice != null || party.problem != null || intent?.status is Status.Failed -> FeedbackKind.WarningToast
                else -> FeedbackKind.Toast
            }
            val tip = kind == FeedbackKind.Toast && pending == null
            if (tip) {
                // A roster drop can remove a tip before its dismissal timer runs.
                DisposableEffect(runtime, local) { onDispose { explained = true } }
            }
            FerrexFeedback(message, kind = kind, subject = pending?.id,
                onDismiss = if (tip) ({ explained = true }) else null,
                action = pending?.let { FerrexStatusAction("Cancel", onClick = ::cancel) })
        }
        if (you != null) {
            val visible = rows.filterNot {
                (separatePlayer || tv) && single && it.actions.active && it.device.key == selected?.key
            }
            visible.groupBy { it.section }.forEach { (section, outputs) ->
                if (section == 3) {
                    DeviceButton("Offline (${outputs.size})", if (expanded) "up" else "down",
                        Modifier.testTag("remote-offline").semantics {
                            stateDescription = if (expanded) "Expanded" else "Collapsed"
                        }, tv = tv) { expanded = !expanded }
                } else if (!separatePlayer || section != 1) {
                    val sectionTitle = when (section) {
                        0 -> if (selected?.group() != null) "Playing together" else "Current playback"
                        1 -> if (selected == null) "Your devices" else "Available devices"
                        else -> "Other devices"
                    }
                    Text(sectionTitle, Modifier.padding(top = 4.dp).semantics { heading() },
                        fontWeight = FontWeight.SemiBold, fontSize = if (tv) 16.sp else 14.sp, color = T.Muted)
                }
                if (section != 3 || expanded) outputs.forEach { output ->
                    val device = output.device
                    val key = device.key
                    val actions = output.actions
                    val session = device.state.session
                    val show = selected?.key != key && device.presence == Presence.ONLINE &&
                        actions.active && device.group() != null
                    val id = key.clientDeviceId
                    androidx.compose.runtime.key(key) {
                        val reveal = !tv && section == 3 && output == outputs.first()
                        val card = Modifier.testTag("remote-screen:$id")
                        DeviceCard(device, you, actions.active, key == selected?.key, details == key, tv, ::title,
                            if (reveal) card.revealWhenPlaced() else card) {
                            @Composable
                            fun action(label: String, name: String, tag: String = name, onClick: () -> Unit) {
                                DeviceButton(label, name, Modifier.testTag("remote-$tag:$id"), device.shownName, tv, onClick = onClick)
                            }
                            if (!busy) {
                                if (show) action("Select", "controls", "follow") {
                                    val target = live(key)?.device
                                    val choice = choices.firstOrNull { key in it.devices }
                                    if (target != null && target.presence == Presence.ONLINE &&
                                        target.state.session?.identity() == session?.identity() &&
                                        target.group()?.member == device.group()?.member && choice != null &&
                                        snapshot != null && runtime.pick(you, snapshot.bootId, choice, key)) {
                                        problem = null
                                    } else problem = changed
                                }
                                actions.remove?.let { value -> action("Remove", "remove") { route(value) } }
                                actions.add?.let { value -> action(if (you == key) "Add here" else "Add", "add") { route(value) } }
                                actions.moveGroup?.let { value -> action("Move", "move", "device") { route(value) } }
                                actions.transfer?.let { transfer ->
                                    action("Move", "move", "device") {
                                        problem = null
                                        if (live(key)?.actions?.transfer != transfer || !runtime.move(transfer, key)) problem = changed
                                    }
                                }
                            }
                            val interactive = show || actions.add != null || actions.remove != null ||
                                actions.moveGroup != null || actions.transfer != null
                            if (tv && (!interactive || busy)) {
                                action(if (details == key) "Less" else "Details", "info") {
                                    details = if (details == key) null else key
                                }
                            }
                        }
                    }
                }
            }
        }
        if (!tv && selected?.state?.session?.controlOnly != true && (!local || state?.session?.channel == null)) {
            WatchPartyEntry(runtime.party, originCurrent, compact)
        }
    }
}

@Composable
private fun ScreenIcon(device: Device, tv: Boolean, tint: androidx.compose.ui.graphics.Color) {
    Box(Modifier.size(if (tv) 48.dp else 42.dp).background(tint.copy(alpha = .1f), CircleShape),
        contentAlignment = Alignment.Center) {
        CompanionIcon(deviceIcon(device.platform), Modifier.size(if (tv) 25.dp else 22.dp), tint)
    }
}

@OptIn(ExperimentalLayoutApi::class, ExperimentalFoundationApi::class)
@Composable
private fun DeviceCard(
    device: Device, you: DeviceKey, active: Boolean, selected: Boolean, expanded: Boolean, tv: Boolean,
    title: (Item) -> String?, modifier: Modifier, actions: @Composable () -> Unit,
) {
    val online = device.presence == Presence.ONLINE
    val tint = when { !online -> T.Muted; active -> T.Teal; else -> T.Text }
    val detail = (if (selected && (device.group()?.screens ?: 0u) > 1u) "Selected · " else "") +
        device.description(you, active, title)
    // Reveal the name and status along with the focused action. A button
    // alone would leave the rest of a tall or newly expanded row clipped.
    val focus = if (tv) {
        val reveal = remember { BringIntoViewRequester() }
        var inside by remember { mutableStateOf(false) }
        LaunchedEffect(inside, expanded) {
            if (inside) {
                withFrameNanos { }
                reveal.bringIntoView()
            }
        }
        Modifier.bringIntoViewRequester(reveal).onFocusChanged { inside = it.hasFocus }.focusGroup()
    } else Modifier
    Surface(modifier.fillMaxWidth().then(focus), shape = RoundedCornerShape(15.dp),
        color = if (active) T.Teal.copy(alpha = .09f) else T.Text.copy(alpha = .04f),
        border = BorderStroke(1.dp, if (active) T.Teal.copy(alpha = .42f) else T.Text.copy(alpha = .09f))) {
        BoxWithConstraints(Modifier.padding(if (tv) 15.dp else 12.dp)) {
            val horizontal = maxWidth > 570.dp && LocalDensity.current.fontScale <= 1.25f
            val identity: @Composable (Modifier) -> Unit = { modifier ->
                Row(modifier.semantics(mergeDescendants = true) {}, verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    ScreenIcon(device, tv, tint)
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                        Text(device.shownName, fontWeight = FontWeight.SemiBold,
                            fontSize = if (tv) 19.sp else 16.sp, lineHeight = if (tv) 24.sp else 21.sp,
                            maxLines = if (expanded) Int.MAX_VALUE else 2, overflow = TextOverflow.Ellipsis,
                            color = if (online) T.Text else T.Muted)
                        Text(detail, color = if (active && online) T.Teal else T.Muted,
                            fontSize = if (tv) 16.sp else 14.sp, lineHeight = if (tv) 21.sp else 19.sp,
                            maxLines = if (expanded) Int.MAX_VALUE else 2, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
            val buttons: @Composable (Modifier) -> Unit = { modifier ->
                FlowRow(modifier, horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                    verticalArrangement = Arrangement.spacedBy(6.dp)) { actions() }
            }
            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (horizontal) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        identity(Modifier.weight(1f))
                        buttons(Modifier.widthIn(max = 346.dp))
                    }
                } else {
                    identity(Modifier.fillMaxWidth())
                    buttons(Modifier.fillMaxWidth())
                }
                if (expanded) {
                    val help = when {
                        !online -> "Open Ferrex on this device and sign in to the same account."
                        device.group() != null -> "Watch party has more controls for screens and guests."
                        device.state.session?.controlOnly == true -> "Only compatible online screens can join this playback."
                        device.state.session?.channel != null -> "Move switches screens and keeps your channel."
                        active -> "Add another screen to watch together, or move playback to it."
                        !device.state.acceptsRemoteStart -> "Start playback from this device to use it as an output."
                        else -> "Start a title to see playback actions for this device."
                    }
                    Text(help, color = T.Muted, fontSize = 16.sp)
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PlaybackSummary(runtime: DeviceConnection, device: Device?, party: PartyView, busy: Boolean, tv: Boolean) {
    val session = device?.state?.session
    val group = device?.group()
    val room = party.current?.takeIf { it.room == group?.room }
    val title = when {
        room != null -> room.media?.title ?: "Choose a title"
        group != null -> group.title ?: "Between titles"
        session?.controlOnly == true -> "Now playing"
        session != null -> session.channel?.title ?: runtime.title(session.item) ?: "Video"
        else -> null
    }
    if (title == null || device == null) {
        if (tv) Text("Choose a title to play, or start a watch party.", color = T.Muted, fontSize = 17.sp)
        return
    }
    val playing = room?.let { it.timeline.ratePpm > 0 } ?: group?.playing ?: (session?.rendering == Rendering.PLAYING)
    val screens = room?.members?.size ?: group?.screens?.toInt() ?: 1
    val output = buildString {
        if (room?.media != null || group?.title != null || session != null) {
            append(if (room == null && group == null && session != null) session.rendering.label()
                else if (playing) "Playing" else "Paused")
            append(" · ")
        }
        if (screens > 1) append("$screens screens · ")
        append(device.shownName)
    }
    val canControl = !busy && device.presence == Presence.ONLINE && when {
        room != null -> room.media != null && ((room.shared && !room.waiting) || room.code != null)
        group != null -> playbackGroupControl(device, if (playing) GroupAction.Pause else GroupAction.Play) != null
        else -> session != null && session.rendering != Rendering.LOADING
    }
    val identity: @Composable (Modifier) -> Unit = { modifier ->
        Row(modifier, verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(14.dp)) {
            ScreenIcon(device, tv, T.Teal)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(title, fontWeight = FontWeight.SemiBold, fontSize = if (tv) 23.sp else 18.sp,
                    lineHeight = if (tv) 28.sp else 24.sp, color = T.Text, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text(output, fontSize = 16.sp, lineHeight = 21.sp, color = T.Teal,
                    maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
        }
    }
    val controls: @Composable () -> Unit = {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            if (canControl) {
                DeviceButton(if (playing) "Pause" else "Play", if (playing) "pause" else "play",
                    Modifier.testTag("devices-toggle"), tv = tv, primary = true) {
                    if (room != null) {
                        val now = runtime.party.state.value.current
                        if (runtime.current(device) && now?.room == room.room &&
                            now.revision == room.revision) runtime.party.toggle()
                    } else if (group != null && runtime.current(device)) {
                        runtime.party.controlGroup(device, if (playing) GroupAction.Pause else GroupAction.Play)
                    } else if (group == null && session != null && runtime.current(device)) {
                        val current = runtime.roster.value?.followedLeader(session.id)
                        if (current?.key == device.key && current.state.session?.identity() == session.identity())
                            runtime.control(session.id, if (playing) Action.Pause else Action.Play)
                    }
                }
            }
            if (room?.media != null && party.browsing && !busy)
                DeviceButton("Watch here", "devices", tv = tv) {
                    if (runtime.current(device) && runtime.party.state.value.current?.room == room.room)
                        runtime.party.watch()
                }
        }
    }
    val shape = RoundedCornerShape(15.dp)
    BoxWithConstraints(Modifier.fillMaxWidth().background(T.Teal.copy(alpha = .08f), shape)
        .border(1.dp, T.Teal.copy(alpha = .38f), shape).padding(16.dp)) {
        if (maxWidth >= 540.dp && LocalDensity.current.fontScale <= 1.25f) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                identity(Modifier.weight(1f))
                controls()
            }
        } else {
            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                identity(Modifier.fillMaxWidth())
                controls()
            }
        }
    }
}

/** A row can end exactly at the bottom of the panel. Show what remains
 * behind the pinned footer, including when a remote is the only input. */
@Composable
internal fun Modifier.partyScroll(tv: Boolean): Modifier {
    val scroll = rememberScrollState()
    if (!tv) return verticalScroll(scroll)
    return drawWithContent {
        drawContent()
        val extent = scroll.maxValue
        if (extent in 1 until Int.MAX_VALUE && size.height > 0) {
            val h = size.height
            val w = 4.dp.toPx()
            val x = size.width + 8.dp.toPx()
            val thumb = (h * h / (h + extent)).coerceAtLeast(26.dp.toPx()).coerceAtMost(h)
            val y = (h - thumb) * scroll.value / extent
            drawRect(T.Text.copy(alpha = .10f), Offset(x, 0f), Size(w, h))
            drawRect(T.Teal.copy(alpha = .78f), Offset(x, y), Size(w, thumb))
        }
    }.verticalScroll(scroll)
}

@OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class)
@Composable
internal fun PlaybackDevicesDialog(runtime: DeviceConnection, local: Boolean, onClose: () -> Unit) {
    val density = LocalDensity.current
    val first = remember { FocusRequester() }
    val party by runtime.party.state.collectAsState()
    val pending by runtime.intent.collectAsState()
    val loading = party.routing != null || party.joining || pending?.transferring == true
    fun close() {
        if (runtime.intent.value?.status is Status.Confirm) runtime.cancel()
        onClose()
    }
    Dialog(onDismissRequest = ::close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        FerrexFeedbackHost(tv = true) {
            BackHandler(onBack = ::close)
            CompositionLocalProvider(LocalDensity provides density) {
                ModernBrowseTypography {
                    Surface(Modifier.padding(24.dp).widthIn(max = 780.dp).fillMaxWidth()
                        .semantics { paneTitle = "Devices" }.testTag("playback-devices"),
                        shape = RoundedCornerShape(22.dp), color = T.Drawer, contentColor = T.Text) {
                        Column(Modifier.padding(horizontal = 20.dp, vertical = 14.dp),
                            verticalArrangement = Arrangement.spacedBy(10.dp)) {
                            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                CompanionIcon("devices", Modifier.size(28.dp), T.Teal)
                                Text("Devices", Modifier.weight(1f).semantics { heading() },
                                    fontSize = 26.sp, fontWeight = FontWeight.SemiBold)
                                DeviceButton("Close", "close", Modifier.focusRequester(first).testTag("devices-close"),
                                    tv = true, onClick = ::close)
                            }
                            Column(Modifier.weight(1f, fill = false).partyScroll(tv = true)) {
                                PlaybackDevices(runtime, local = local, tv = true)
                            }
                            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                                DeviceButton("Watch party", "party", Modifier.testTag("watch-party-open"),
                                    tv = true, onClick = runtime.party::open)
                                val detail = when {
                                    party.current?.programme?.live != null -> "People watching this channel"
                                    party.current != null -> "People, queue and host controls"
                                    else -> "Invite people or join with a code"
                                }
                                Text(detail,
                                    color = T.Muted, fontSize = 16.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
                            }
                        }
                    }
                }
            }
            val windowFocused = LocalWindowInfo.current.isWindowFocused
            val input = LocalInputModeManager.current
            LaunchedEffect(windowFocused, loading) {
                if (windowFocused) {
                    input.requestInputMode(InputMode.Keyboard)
                    withFrameNanos { }
                    first.requestFocus()
                }
            }
        }
    }
}
