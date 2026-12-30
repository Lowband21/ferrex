package com.ferrex.android.ui.home

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.Popup
import androidx.media3.common.Player
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.playback.PlaybackControl
import com.ferrex.android.core.playback.service.MusicOutput
import com.ferrex.android.core.playback.service.SavedMusicSession
import com.ferrex.android.ui.player.CatalogPlayer
import com.ferrex.connectivity.CatalogTitle
import com.ferrex.connectivity.CatalogPlaylist
import java.text.DateFormat
import java.util.Date
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

@Composable
internal fun DownloadButton(libraries: PersonalLibraries, title: CatalogTitle?, album: Boolean, playlist: CatalogPlaylist? = null) {
    val context = LocalContext.current
    val network = libraries.browser.network
    val copies by SavedMedia.copies.collectAsState()
    val identity = network.binding.route.identity
    val busy = copies.transferring && copies.account == identity.accountId &&
        copies.generation == identity.loginGeneration
    TextButton(enabled = !libraries.screen.busy && !busy, onClick = {
        SavedMedia.transfer(context, network, title, libraries.screen.audioKbps, album, playlist)
    }) { Text(if (playlist != null) "Download playlist" else if (album) "Download album" else "Download") }
    if (copies.account == identity.accountId && copies.generation == identity.loginGeneration) {
        copies.notice?.let { text ->
            TextButton(enabled = busy, onClick = { SavedMedia.cancel() }) {
                Text(text + (copies.percent?.let { " · " + it + "% · Pause" } ?: ""), maxLines = 2)
            }
        }
    }
}

@Composable
internal fun DownloadsButton(login: SignedInSession, network: CatalogNetwork?) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val copies by SavedMedia.copies.collectAsState()
    if (copies.account != login.user.id || copies.generation != login.loginGeneration ||
        (copies.entries.isEmpty() && copies.limitsGib.isEmpty() && !copies.transferring && copies.notice == null)) return
    var expanded by remember(copies.generation) { mutableStateOf(false) }
    var problem by remember { mutableStateOf<String?>(null) }
    val current by MusicOutput.offline.collectAsState()
    TextButton(onClick = { expanded = true; SavedMedia.page(copies.page) }) {
        Text("Downloads" + (copies.percent?.let { " · " + it + "%" } ?: ""))
    }
    if (!expanded) return
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(Unit) {
        while (true) { delay(10_000); now = System.currentTimeMillis() }
    }
    Dialog(onDismissRequest = { expanded = false }, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(Modifier.fillMaxSize()) {
            Column(Modifier.safeDrawingPadding().padding(16.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Downloads", style = MaterialTheme.typography.headlineSmall, modifier = Modifier.weight(1f))
                    TextButton(onClick = { expanded = false }) { Text("Done") }
                }
                Text("Signing out removes these copies.")
                if (copies.limitsGib.isNotEmpty()) {
                    var choosing by remember(copies.generation) { mutableStateOf(false) }
                    Box {
                        TextButton(enabled = !copies.transferring, onClick = { choosing = true }) {
                            Text(copies.reservedMib.toString() + " MiB reserved · Download limit " + copies.limitGib + " GiB")
                        }
                        DropdownMenu(expanded = choosing, onDismissRequest = { choosing = false }) {
                            copies.limitsGib.forEach { gib ->
                                DropdownMenuItem(
                                    text = { Text(gib.toString() + " GiB") },
                                    onClick = {
                                        choosing = false
                                        SavedMedia.changeLimit(copies, gib)
                                    },
                                )
                            }
                        }
                    }
                }
                (problem ?: copies.notice)?.let { Text(it) }
                if (copies.transferring) TextButton(onClick = { SavedMedia.cancel() }) { Text("Pause download") }
                LazyColumn(Modifier.weight(1f)) {
                    val selected = copies.lists.firstOrNull { it.id == copies.selected }
                    if (selected == null) {
                        items(copies.lists, key = { "list-" + it.id }) { list ->
                            TextButton(onClick = { SavedMedia.page(0, list.id) }) {
                                Text(list.name + " · " + list.count + " items")
                            }
                        }
                    } else item {
                        Text(selected.name, style = MaterialTheme.typography.titleLarge)
                        if (!selected.recordListens) Text("Independent · Listening stays on this device.")
                        Row {
                            TextButton(onClick = { SavedMedia.page(0, null) }) { Text("All downloads") }
                            TextButton(enabled = !copies.transferring && current == null,
                                onClick = { SavedMedia.removeList(selected.id) }) { Text("Remove list only") }
                        }
                    }
                    itemsIndexed(copies.entries, key = { i, row -> row.key + "-" + i }) { index, row ->
                        val full = row.received == row.byteLen
                        val ready = full && row.expiresMs > now
                        val expires = DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(row.expiresMs))
                        val status = when {
                            !full -> (row.received * 100uL / row.byteLen).toString() + "% saved"
                            !ready -> "Expired"
                            else -> "Until " + expires
                        }
                        Text(row.title.title, style = MaterialTheme.typography.titleMedium)
                        if (row.localPositionOnly) {
                            Text("Position saved on this device only. Renew to resume syncing.",
                                style = MaterialTheme.typography.bodySmall)
                        }
                        Text(listOfNotNull(row.artist, row.album, row.audioKbps?.let { "AAC " + it }, status)
                            .joinToString(" · "), style = MaterialTheme.typography.bodySmall)
                        Row {
                            TextButton(enabled = ready, onClick = {
                                problem = null
                                scope.launch {
                                    if (!MusicOutput.yieldForNewItem()) {
                                        problem = "Stop the active player first."
                                        return@launch
                                    }
                                    val order = SavedMedia.order(copies, index, row.key)
                                    if (order == null) { problem = "Selection changed. Reopen Downloads."; return@launch }
                                    val source = SavedMedia.open(order.steps[order.index.toInt()]) ?: return@launch
                                    val session = SavedMusicSession(context, source, order.steps, order.index.toInt())
                                    if (!MusicOutput.playSaved(context, session)) {
                                        session.release()
                                        problem = "Stop the active player first."
                                    } else expanded = false
                                }
                            }) { Text(if (row.resumeMs != null) "Resume" else "Play") }
                            TextButton(enabled = network != null && !copies.transferring && current == null, onClick = {
                                network?.let { SavedMedia.transfer(context, it, row.title, row.audioKbps, false) }
                            }) { Text(if (full) "Renew" else "Continue") }
                            TextButton(enabled = !copies.transferring && current == null, onClick = {
                                SavedMedia.remove(row.key)
                            }) { Text("Remove") }
                        }
                        HorizontalDivider()
                    }
                }
                Row {
                    TextButton(enabled = copies.page > 0, onClick = { SavedMedia.page(copies.page - 1) }) { Text("Previous") }
                    TextButton(enabled = copies.more, onClick = { SavedMedia.page(copies.page + 1) }) { Text("More") }
                }
            }
        }
    }
}

@Composable
internal fun SavedPlayback(login: SignedInSession, network: CatalogNetwork?) {
    val context = LocalContext.current
    val active by MusicOutput.offline.collectAsState()
    val generation = login.loginGeneration ?: return
    LaunchedEffect(generation, login.user.id, login.online, network, active) {
        if (!login.online || network != null)
            SavedMedia.attach(context, login.user.id, generation, network)
    }
    val session = active ?: return
    val source by session.input.collectAsState()
    val copies by SavedMedia.copies.collectAsState()
    if (copies.generation != generation || copies.account != login.user.id || !source.current()) return
    val expanded by session.expanded.collectAsState()
    val stop = { MusicOutput.stop(session) }
    val title = source.item.title.title
    if (expanded || source.playback.video) {
        Dialog(onDismissRequest = {}, properties = DialogProperties(usePlatformDefaultWidth = false,
            dismissOnClickOutside = false, dismissOnBackPress = false)) {
            Surface(Modifier.fillMaxSize()) {
                key(source) { CatalogPlayer(source, title, null, source.item.media, music = session, back = stop, revoke = stop) }
            }
        }
    } else {
        var playing by remember(session, source) { mutableStateOf(session.player.playWhenReady) }
        DisposableEffect(session, source) {
            val listener = object : Player.Listener {
                override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) { playing = playWhenReady }
            }
            session.player.addListener(listener)
            onDispose { if (MusicOutput.offline.value === session) session.player.removeListener(listener) }
        }
        Popup(alignment = Alignment.BottomCenter) {
            Surface(Modifier.navigationBarsPadding().padding(bottom = 78.dp, start = 12.dp, end = 12.dp)
                .widthIn(max = 620.dp).fillMaxWidth(), shadowElevation = 8.dp, shape = MaterialTheme.shapes.large) {
                Row(Modifier.padding(horizontal = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                    TextButton(onClick = { session.expanded.value = true }, modifier = Modifier.weight(1f)) {
                        Text(title, maxLines = 1)
                    }
                    TextButton(onClick = { session.command(PlaybackControl.SetPlaying(!playing)) }) {
                        Text(if (playing) "Pause" else "Play")
                    }
                    TextButton(onClick = { session.finish() }) { Text("Stop") }
                }
            }
        }
    }
}
