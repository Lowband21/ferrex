package com.ferrex.android.ui.companion

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.ferrex.android.core.remote.WatchParty
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.theme.ModernBrowseTheme as T
import com.ferrex.android.ui.theme.ModernBrowseTypography
import com.ferrex.remote.core.*

private fun PartyHealth.label() = when (this) {
    PartyHealth.BROWSING -> "Browsing"
    PartyHealth.LOADING -> "Opening…"
    PartyHealth.ALIGNING -> "Syncing…"
    PartyHealth.BEST_EFFORT -> "Best effort"
    PartyHealth.READY -> "In sync"
    PartyHealth.BUFFERING -> "Buffering…"
    PartyHealth.RECONNECTING -> "Reconnecting…"
}

private fun PartyProblem.label() = when (this) {
    PartyProblem.UNAVAILABLE -> "Check the code, your watch party permissions and access to this title on the same server."
    PartyProblem.BUSY -> "Finish the current device transfer or leave your other party first."
    PartyProblem.QUEUE_FULL -> "The queue is full. Remove an item before adding another."
    PartyProblem.CANNOT_SHARE -> "Every screen needs access to this title. Check the channel or choose another title."
    PartyProblem.FULL -> "This party already has ten screens."
    PartyProblem.TOO_MANY_ATTEMPTS -> "Too many tries. Wait a minute and try again."
    PartyProblem.HOST_ONLY -> "Only the host can change playback right now."
    PartyProblem.CHANGED -> "Playback just changed. Try again."
    PartyProblem.ENDED -> "The watch party ended. You can continue on this screen."
    PartyProblem.DISCONNECTED -> "The server didn’t respond. Check your connection and try again."
}

@Composable
internal fun WatchPartyEntry(party: WatchParty, current: () -> Boolean = { true }) {
    val state by party.state.collectAsState()
    val room = state.current
    Row(Modifier.fillMaxWidth().padding(bottom = 12.dp)
        .background(T.DetailsAction, RoundedCornerShape(12.dp))
        .clickable(role = androidx.compose.ui.semantics.Role.Button) { if (current()) party.open() }
        .testTag("watch-party-open").padding(16.dp),
        horizontalArrangement = Arrangement.spacedBy(14.dp), verticalAlignment = Alignment.CenterVertically) {
        BrowseIcon("party", size = 24.dp, tint = T.Teal)
        Column(Modifier.weight(1f)) {
            Text("Watch party", color = T.Text, fontWeight = FontWeight.SemiBold, fontSize = 17.sp)
            val detail = if (room == null) "Start or join on this screen" else
                "${room.members.size} screens  ·  " + (room.media?.title ?: "Nothing playing")
            Text(detail, color = T.Muted, fontSize = 14.sp)
        }
    }
}

private fun PartyHealth.detail() = when (this) {
    PartyHealth.BROWSING -> "Still in the room. The next title opens on this screen, too."
    PartyHealth.LOADING -> "This screen is opening its copy of the title."
    PartyHealth.ALIGNING -> "The player is matching its position to the party clock."
    PartyHealth.READY -> "Recent playback positions match the party clock."
    PartyHealth.BEST_EFFORT -> "This screen follows the party clock, but the player can’t verify precise timing."
    PartyHealth.BUFFERING -> "This player needs more video. A sustained stall can pause the party."
    PartyHealth.RECONNECTING -> "This screen is paused while it reconnects to the server."
}

private class Confirmation(val copy: String, val label: String, val member: String? = null, val accept: () -> Unit)

/** One dialog over the current destination. Neither a code nor a host action survives sign-out.
 * An explicit keypad keeps the TV entry usable with just a remote and no software keyboard. */
@Composable
internal fun WatchPartyHost(party: WatchParty, playingHere: Boolean, tv: Boolean) {
    val open by party.panel.collectAsState()
    val state by party.state.collectAsState()
    val room = state.current
    if (!open) {
        if (playingHere && room != null && (room.waiting || state.reconnecting)) {
            Box(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing).padding(top = 24.dp),
                contentAlignment = Alignment.TopCenter) {
                Text(if (state.reconnecting) "Reconnecting to watch party…" else "Watch party · Waiting for buffering…",
                    modifier = Modifier.background(T.Canvas.copy(alpha = .94f), RoundedCornerShape(12.dp))
                        .semantics { liveRegion = LiveRegionMode.Polite }.padding(horizontal = 16.dp, vertical = 10.dp),
                    color = T.Text, fontSize = 16.sp)
            }
        }
        return
    }
    WatchPartyDialog(party, state, playingHere, tv)
}

@OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class)
@Composable
internal fun WatchPartyDialog(party: WatchParty, state: PartyView, playingHere: Boolean, tv: Boolean) {
    val room = state.current
    val notice by party.notice.collectAsState()
    val offered by party.selection.collectAsState()
    val pages = remember(party,room?.room) { PartyPages(offered) }
    val pageFocus = remember { FocusRequester() }
    LaunchedEffect(state.choosing, pages.submitted, state.problem) {
        if (pages.submitted && !state.choosing) {
            pages.submitted = false
            if (state.problem == null && state.available) pages.queue()
        }
    }
    val preparing by party.openingTitle.collectAsState()
    val opening = preparing || state.joining && state.browsing && !state.reconnecting
    val unsupported by party.unsupported.collectAsState()
    var code by remember(party, room?.room) { mutableStateOf("") }
    var confirm by remember(room?.room, room?.code, playingHere) { mutableStateOf<Confirmation?>(null) }
    var returnTo by remember(room?.room) { mutableStateOf<String?>(null) }
    val restore = remember { FocusRequester() }
    val cancel = {
        if (confirm != null) {
            returnTo = confirm?.member
            confirm = null
        } else if (opening || !pages.back()) party.dismiss()
    }
    val first = remember { FocusRequester() }
    val lobby = remember { FocusRequester() }
    // A separate Android window otherwise drops the TV's display-size setting.
    val density = LocalDensity.current
    Dialog(onDismissRequest = cancel, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        BackHandler(onBack = cancel)
        CompositionLocalProvider(LocalDensity provides density) {
            ModernBrowseTypography {
                Surface(Modifier.padding(if (tv) 24.dp else 14.dp).imePadding()
                    .widthIn(max = if (tv) 560.dp else 460.dp).fillMaxWidth()
                    .semantics { paneTitle = "Watch party" }.testTag("watch-party"),
                    shape = RoundedCornerShape(18.dp), color = T.Drawer, contentColor = T.Text) {
                    Column(Modifier.padding(horizontal = 20.dp, vertical = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                            Text("Watch party", fontWeight = FontWeight.SemiBold, fontSize = 23.sp,
                                modifier = Modifier.weight(1f).semantics { heading() })
                            if (tv && confirm == null && room == null && state.available && !state.joining) {
                                PartyAction("Refresh devices", onClick = party::discover)
                            }
                            PartyAction(when {
                                confirm != null || opening || state.joining && room == null -> "Cancel"
                                pages.page != PartyPanel.People -> "Back"
                                else -> "Close"
                            },
                                modifier = Modifier.focusRequester(first).testTag("party-close"), onClick = cancel)
                        }
                        if (room?.programme != null && !opening && confirm == null &&
                            pages.page in listOf(PartyPanel.People, PartyPanel.Queue)) {
                            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                PartyAction("People · ${room.members.size}", Modifier.weight(1f).testTag("party-people"),
                                    primary = pages.page == PartyPanel.People) { pages.people() }
                                PartyAction("Queue · ${room.programme?.queue?.size ?: 0}", Modifier.weight(1f).testTag("party-queue"),
                                    primary = pages.page == PartyPanel.Queue) { pages.queue() }
                            }
                        }
                        key(room?.room, confirm, pages.page, pages.restoredPage, state.page?.offset) {
                            Column(Modifier.fillMaxWidth().weight(1f, fill = false).verticalScroll(rememberScrollState()).padding(vertical = 6.dp),
                                verticalArrangement = Arrangement.spacedBy(12.dp)) {
                                val question = confirm
                                if (question != null) {
                                    Text(question.copy, color = T.Text, fontSize = 18.sp)
                                    PartyAction(question.label, primary = true, modifier = Modifier.testTag("party-confirm")) {
                                        confirm = null
                                        question.accept()
                                    }
                                } else {
                                    (notice ?: state.problem?.label())?.let {
                                        Text(it, color = T.Text, fontSize = 16.sp, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                                    }
                                    if (opening) Text(if (state.reconnecting) "Reconnecting…" else "Opening this title on your screen…", color = T.Muted)
                                    else if (room != null && pages.page != PartyPanel.People && room.programme != null) {
                                        Programme(party, state, room, pages, tv, pageFocus)
                                    }
                                    else if (room != null) Room(party, room, state, tv, returnTo, restore) { confirm = it }
                                    else if (state.joining) Text("Checking access to this title…", color = T.Muted)
                                    else if (state.available) Lobby(party, state.rooms, state.continuous, playingHere, tv, lobby, code, { code = it }) { confirm = it }
                                    else Text(if (unsupported) "This server doesn’t support watch parties yet." else "Connecting to your server…", color = T.Muted)
                                }
                            }
                        }
                        if (room != null && pages.page == PartyPanel.People && !opening && confirm == null) {
                            HorizontalDivider(color = T.Muted.copy(alpha = .25f))
                            PartyAction("Leave party", modifier = Modifier.fillMaxWidth().testTag("party-leave")) {
                                if (room.code != null && room.members.size > 1 && !room.hasSuccessor() && !state.reconnecting) {
                                    confirm = Confirmation("End this party and pause playback on every screen?", "End party") { party.end(room.room) }
                                } else party.leave()
                            }
                        }
                    }
                }
            }
        }
        val hasFocus = LocalWindowInfo.current.isWindowFocused
        val input = LocalInputModeManager.current
        LaunchedEffect(tv, hasFocus, room?.room, confirm, state.joining, state.available, opening,
            pages.page, state.searching, state.choosing, pages.restoredPage) {
            if (tv && hasFocus) {
                // A dialog acquires its own window and input mode after composition.
                // A pointer used in the previous window must not strand the remote.
                input.requestInputMode(InputMode.Keyboard)
                withFrameNanos { }
                val enteringCode = room == null && confirm == null && !state.joining && state.available
                val member = returnTo
                val restoreRow = member != null && confirm == null && room?.code != null &&
                    !state.reconnecting && room.members.any { it.id == member && it.canHost && !it.yours && it.health != PartyHealth.RECONNECTING }
                when {
                    restoreRow -> restore.requestFocus()
                    enteringCode -> lobby.requestFocus()
                    pages.page != PartyPanel.People && !opening && !state.searching && !state.choosing &&
                        !state.reconnecting -> {
                        // A result can disappear or become an empty page before
                        // the next frame. Keep a reachable exit in that case.
                        try { pageFocus.requestFocus() } catch (_: IllegalStateException) { first.requestFocus() }
                    }
                    else -> first.requestFocus()
                }
                returnTo = null
            }
        }
    }
}

@Composable
private fun Lobby(party: WatchParty, rooms: List<PartyListing>, continuous: Boolean, playingHere: Boolean, tv: Boolean,
    lobby: FocusRequester, code: String, updateCode: (String) -> Unit, ask: (Confirmation) -> Unit) {
    fun join(action: () -> Unit) {
        if (playingHere) ask(Confirmation("Replace what’s playing on this screen and join the party?", "Replace and join", accept = action))
        else action()
    }
    val host = playingHere && party.canHostHere
    if (host) {
        PartyAction("Start a party here", primary = true, modifier = Modifier.fillMaxWidth().focusRequester(lobby).testTag("party-start"), onClick = party::start)
        Text("Pauses this scene while people join. Everyone can control playback until you switch to host only.", color = T.Muted)
    } else if (continuous && !playingHere) {
        PartyAction("Start a party", primary = true, modifier = Modifier.fillMaxWidth().testTag("party-start"), onClick = party::start)
        Text("Invite people first, then pick a movie, episode or channel.", color = T.Muted)
    } else Text("Play a movie or episode here to host a party.", color = T.Muted)
    if (rooms.isNotEmpty()) {
        Text("On your devices", color = T.Text, fontWeight = FontWeight.SemiBold)
        rooms.forEachIndexed { index, room ->
            val focus = if (!host && index == 0) Modifier.focusRequester(lobby) else Modifier
            PartyAction("Join ${room.device}  ·  ${room.screens} watching", modifier = Modifier.fillMaxWidth().then(focus)) {
                join { party.joinOwn(room.room) }
            }
        }
    }
    Text(if (tv) "Enter the code from your host" else "Join with a code",
        color = T.Text, fontSize = 19.sp, fontWeight = FontWeight.SemiBold)
    if (!tv) Text("Use the six characters from the host on this Ferrex server.", color = T.Muted)
    if (tv) {
        val joinButton = remember { FocusRequester() }
        LaunchedEffect(code.length) { if (code.length == 6) joinButton.requestFocus() }
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Code(code.padEnd(6, '·'), Modifier.weight(1f))
            PartyAction("Erase") { updateCode(code.dropLast(1)) }
            PartyAction("Join", primary = true, modifier = Modifier.focusRequester(joinButton).testTag("party-join")) { join { party.join(code) } }
        }
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            "ABCDEFGHJKLMNPQRSTUVWXYZ23456789".chunked(8).forEach { keys ->
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    keys.forEach { key ->
                        val focus = if (key == 'A' && !host && rooms.isEmpty()) Modifier.focusRequester(lobby) else Modifier
                        PartyAction(key.toString(), modifier = Modifier.weight(1f).then(focus).testTag("party-key-$key")) {
                            if (code.length < 6) updateCode(code + key)
                        }
                    }
                }
            }
        }
    } else {
        OutlinedTextField(value = code, onValueChange = { raw ->
            updateCode(raw.uppercase().filter { it in 'A'..'Z' || it in '0'..'9' }.take(6))
        }, modifier = Modifier.fillMaxWidth().testTag("party-code"),
            label = { Text("Party code") }, singleLine = true,
            keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Characters, imeAction = ImeAction.Go),
            keyboardActions = KeyboardActions(onGo = { join { party.join(code) } }),
            colors = OutlinedTextFieldDefaults.colors(focusedTextColor = T.Text, unfocusedTextColor = T.Text,
                focusedLabelColor = T.Teal, unfocusedLabelColor = T.Muted, cursorColor = T.Teal, focusedBorderColor = T.Teal))
        PartyAction("Join party", primary = true, modifier = Modifier.fillMaxWidth().testTag("party-join")) { join { party.join(code) } }
    }
    if (!tv) PartyAction("Refresh my devices", onClick = party::discover)
}

private fun PartySnapshot.hasSuccessor() = members.any { !it.yours && it.canHost }

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun Room(party: WatchParty, room: PartySnapshot, state: PartyView, tv: Boolean,
    restoreMember: String?, restore: FocusRequester, ask: (Confirmation) -> Unit) {
    val context = LocalContext.current
    val code = room.code
    val playing = room.timeline.ratePpm > 0
    val host = code != null
    val reconnecting = state.reconnecting
    room.programme?.channel?.let { Text("Channel · $it", color = T.Teal) }
    Text(room.media?.title ?: "Nothing playing", color = T.Text, fontWeight = FontWeight.SemiBold, fontSize = 20.sp)
    Text(when {
        reconnecting -> "Reconnecting… This screen is paused."
        room.programme?.blocked == true -> "The next item couldn’t play on every screen. Check the queue or choose another title."
        room.media == null -> "Everyone stays in the party between titles."
        room.waiting -> "Waiting for buffering to finish. Playback will resume together."
        playing -> "Playing together"
        else -> "Paused"
    }, color = T.Muted, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
    if (!reconnecting) {
        if (room.media != null && room.programme != null) {
            if (state.browsing) PartyAction("Return to playback", Modifier.fillMaxWidth().testTag("party-return"), primary = true, onClick = party::watch)
            if (host) PartyAction("Stop for everyone", Modifier.fillMaxWidth().testTag("party-stop"), onClick = party::stop)
        }
        if (code != null) {
            Text("Invite people on your server", color = T.Muted)
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Code(code, Modifier.weight(1f))
                if (!tv) {
                    var copied by remember(code) { mutableStateOf(false) }
                    PartyAction(if (copied) "Copied" else "Copy code") {
                        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        clipboard.setPrimaryClip(ClipData.newPlainText("Ferrex watch party", code))
                        copied = true
                    }
                }
            }
        }
        if (room.media != null && (host || room.shared && !room.waiting)) {
            PartyAction(when { room.waiting -> "Play anyway"; playing -> "Pause for all"; else -> "Play for all" },
                primary = true, modifier = Modifier.fillMaxWidth().testTag("party-toggle"), onClick = party::toggle)
        }
        Text(if (room.shared) "Everyone can play, pause and seek." else "Only the host can control playback.", color = T.Muted)
        if (host) PartyAction(if (room.shared) "Switch to host only" else "Let everyone control playback",
            modifier = Modifier.fillMaxWidth(), onClick = party::share)
    }
    Text("Screens  ·  ${room.members.size} of 10", fontWeight = FontWeight.SemiBold, color = T.Text)
    var expanded by remember(room.room) { mutableStateOf<String?>(null) }
    room.members.forEachIndexed { index, screen ->
        key(screen.id) {
            val canHost = host && screen.canHost && !screen.yours && !reconnecting && screen.health != PartyHealth.RECONNECTING
            val details = !canHost && expanded == screen.id
            val reveal = remember { BringIntoViewRequester() }
            var focused by remember { mutableStateOf(false) }
            LaunchedEffect(details, focused) {
                if (tv && focused && details) { withFrameNanos { }; reveal.bringIntoView() }
            }
            val modifier = if (canHost) Modifier else Modifier
                .testTag("party-screen-${screen.id}")
                .background(if (focused) T.DetailsAction else androidx.compose.ui.graphics.Color.Transparent, RoundedCornerShape(10.dp))
                .then(if (focused) Modifier.border(2.dp, T.Teal, RoundedCornerShape(10.dp)) else Modifier)
                .onFocusChanged { focused = it.isFocused }
                .clickable(role = androidx.compose.ui.semantics.Role.Button) { expanded = if (details) null else screen.id }
            Column(Modifier.fillMaxWidth().bringIntoViewRequester(reveal).then(modifier).padding(horizontal = 8.dp, vertical = 6.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        val name = screen.name + (if (screen.yours) " · You" else "") + (if (screen.host) " · Host" else "")
                        Text(name, color = T.Text, fontWeight = FontWeight.Medium)
                        Text("${screen.platform} ${index+1}  ·  ${screen.health.label()}", color = T.Muted)
                    }
                    if (canHost) {
                        val focus = if (restoreMember == screen.id) Modifier.focusRequester(restore) else Modifier
                        PartyAction("Make host", modifier = focus.testTag("party-host-${screen.id}")) {
                            ask(Confirmation("Make ${screen.name} on ${screen.platform} ${index+1} the host? They’ll control invites and can end the party.",
                                "Make host", screen.id) { party.transfer(room.room, room.revision, screen.id) })
                        }
                    } else Text(if (details) "Less" else "Details", color = T.Teal)
                }
                if (details) Text(screen.health.detail(), modifier = Modifier.testTag("party-explanation"), color = T.Muted)
            }
        }
    }
    Text("Audio, subtitles and volume stay on this screen.", color = T.Muted)
    if (!reconnecting && !state.browsing && room.media != null) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.CenterVertically) {
            PartyAction("Resync here", onClick = party::resync)
            room.members.firstOrNull { it.yours }?.let { Text(it.health.label(), color = T.Muted) }
        }
    }
    if (host) {
        if (room.members.size > 1) {
            Text(if (room.hasSuccessor()) "If you leave, another screen will host."
                 else "Leaving ends the party. No other screen can host.", color = T.Muted)
        }
        if (!reconnecting) PartyAction("End for everyone…", modifier = Modifier.testTag("party-end")) {
            ask(Confirmation("End this party and pause playback on every screen?", "End party") { party.end(room.room) })
        }
    }
}

@Composable
private fun Code(code: String, modifier: Modifier) {
    Text(code.chunked(3).joinToString(" "), modifier, fontFamily = FontFamily.Monospace,
        fontSize = 28.sp, fontWeight = FontWeight.SemiBold, letterSpacing = 1.sp, color = T.Text)
}

@Composable
internal fun PartyAction(label: String, modifier: Modifier = Modifier, primary: Boolean = false, onClick: () -> Unit) {
    var focused by remember { mutableStateOf(false) }
    val background = when { focused -> T.Teal; primary -> T.PlayAction; else -> T.DetailsAction }
    Button(onClick, modifier.heightIn(min = 48.dp).onFocusChanged { focused = it.isFocused },
        border = if (focused) BorderStroke(2.dp, T.Text) else null,
        shape = RoundedCornerShape(10.dp), contentPadding = PaddingValues(horizontal = 10.dp, vertical = 8.dp),
        colors = ButtonDefaults.buttonColors(containerColor = background,
            contentColor = if (focused || primary) T.Canvas else T.Text)) {
        Text(label, fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
    }
}

