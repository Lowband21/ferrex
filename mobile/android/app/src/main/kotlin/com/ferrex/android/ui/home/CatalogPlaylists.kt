package com.ferrex.android.ui.home

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.ferrex.android.core.browse.CatalogCommand
import com.ferrex.android.core.collections.SharingKind
import com.ferrex.android.core.collections.SharingTarget
import com.ferrex.android.ui.sharing.VisibilityButton
import com.ferrex.connectivity.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

@Composable
internal fun PlaylistButton(libraries: PersonalLibraries) {
    val screen = libraries.screen
    var shown by remember(libraries.browser, screen.visit) { mutableStateOf(false) }
    TextButton(enabled = !screen.busy, onClick = { shown = true }) { Text("Playlists") }
    if (shown) PlaylistEditor(libraries) { shown = false }
}

@Composable
internal fun PlaylistEditor(libraries: PersonalLibraries, close: () -> Unit) {
    val browser = libraries.browser
    val screen = libraries.screen
    val visit = screen.visit
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var note by remember { mutableStateOf<String?>(null) }
    var page by remember { mutableStateOf<CatalogPlaylists?>(null) }
    var next by remember { mutableStateOf<CatalogRequestHandle?>(null) }
    var chosen by remember { mutableStateOf<CatalogPlaylist?>(null) }
    var confirming by remember { mutableStateOf(false) }
    var name by remember { mutableStateOf("") }
    val detail = screen.detail?.takeIf { it.choices.isNotEmpty() }
    val queue = remember(visit) { browser.queuedTitles() }
    val type = when (screen.shelf) {
        "songs", "videos", "films", "episodes", "favorites", "recent", "resume",
        "top", "rated", "unplayed", "composers", "conductors", "performers", "labels", "years",
        "works", "codecs", "genres", "studios", "premieres", "formats", "staff", "cast", "languages",
        "subtitles" -> screen.shelf
        else -> if (screen.selected?.family == "music") "songs" else "all"
    }
    var favorites by remember { mutableStateOf(false) }
    var minimum by remember { mutableIntStateOf(0) }

    fun send(action: CatalogListAction, continuation: CatalogRequestHandle? = null) {
        if (busy) return
        busy = true
        confirming = false
        note = null
        scope.launch {
            try {
                var answer = browser.playlists(visit, action, continuation)
                val selected = when (action) {
                    CatalogListAction.Index -> null
                    is CatalogListAction.Read -> answer.first.lists.single()
                    is CatalogListAction.Delete -> {
                        answer = browser.playlists(visit, CatalogListAction.Index)
                        null
                    }
                    else -> {
                        val saved = answer.first.lists.single()
                        answer = browser.playlists(visit, CatalogListAction.Read(saved))
                        saved
                    }
                }
                chosen = selected
                name = selected?.name.orEmpty()
                page = answer.first
                next = answer.second
            } catch (error: CancellationException) {
                throw error
            } catch (_: Exception) {
                note = "Could not open or save this playlist. Refresh the list before trying again."
            } finally {
                busy = false
            }
        }
    }
    fun play(list: CatalogPlaylist, entry: String?) {
        if (entry == null && list.access != null) {
            if (!browser.tunePlaylist(visit, list)) {
                note = "Couldn’t start the group. Check your connection and Sync Play permissions."
                return
            }
        } else libraries.send(visit, CatalogCommand.Playlist(list, entry))
        close()
    }
    LaunchedEffect(visit) { send(CatalogListAction.Index) }
    val list = chosen
    var picked by remember(list) { mutableStateOf<String?>(null) }
    if (list != null && picked != null) {
        val entry = page?.entries?.firstOrNull { it.id == picked && it.title.available }
        if (entry != null) {
            AlertDialog(onDismissRequest = { picked = null },
                title = { Text(entry.title.title) },
                text = { Text("Join at the group’s current track, or start here on this device. Joining won’t change what others hear.") },
                confirmButton = { Button(onClick = { picked = null; play(list, null) }) { Text("Join") } },
                dismissButton = { TextButton(onClick = { picked = null; play(list, entry.id) }) { Text("Play on my own") } })
            return
        }
    }
    val canEdit = list?.imported != true && list?.access?.owner != false
    val valid = name.isNotBlank() && name.toByteArray().size <= 256 && !busy
    Dialog(onDismissRequest = { if (!busy) close() },
        properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(shape = MaterialTheme.shapes.extraLarge, modifier = Modifier
            .widthIn(max = 660.dp).fillMaxWidth(.96f).fillMaxHeight(.9f)) {
            Column(Modifier.padding(18.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(Modifier.fillMaxWidth()) {
                    Text(list?.name ?: "Playlists", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
                    TextButton(enabled = !busy, onClick = { send(CatalogListAction.Index) }) {
                        Text(if (list == null) "Refresh" else "All playlists")
                    }
                    TextButton(enabled = !busy, onClick = close) { Text("Done") }
                }
                note?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                if (list != null) list.access?.let { access ->
                    if (access.smart) Text(if (access.owner)
                        "Sharing uses your current filters at each group start. The changing track list can reveal what you listen to."
                        else "The owner’s filters set the order when the group starts.", style = MaterialTheme.typography.bodySmall)
                    if (access.owner) {
                        VisibilityButton(SharingTarget(SharingKind.Playlist, list.id, list.library, list.revision),
                            list.name, !busy, access.visibility) { send(CatalogListAction.Index) }
                    }
                    val mode = if (access.visibility == "private") "My devices"
                        else if (access.sharedProgress) "Shared controls" else "First listener controls playback"
                    val history = if (access.recordListens) "Library history" else "Independent history"
                    Text("$mode · $history", style = MaterialTheme.typography.bodySmall)
                }
                if (canEdit) OutlinedTextField(name, { if (it.toByteArray().size <= 256) name = it },
                    label = { Text("Playlist name") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                if (list == null) {
                    detail?.let { Text("Add " + it.summary.title + " to a new or existing list.") }
                    Text("Smart playlist · " + type + if (screen.search.isBlank()) "" else " · " + screen.search)
                    Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        FilterChip(favorites, { favorites = !favorites }, label = { Text("Favorites only") })
                        TextButton(onClick = { minimum = (minimum + 1) % 6 }) {
                            Text(if (minimum == 0) "Any rating" else "At least " + minimum + " stars")
                        }
                    }
                }
                Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (list == null) {
                        Button(enabled = valid, onClick = {
                            send(CatalogListAction.Create(name.trim(), listOfNotNull(detail?.summary?.target), null))
                        }) { Text("Create") }
                        if (queue.isNotEmpty()) TextButton(enabled = valid, onClick = {
                            send(CatalogListAction.Create(name.trim(), queue, null))
                        }) { Text("Save queue") }
                        TextButton(enabled = valid, onClick = {
                            send(CatalogListAction.Create(name.trim(), emptyList(),
                                CatalogRule(type, screen.search, minimum.toUByte(), favorites, false)))
                        }) { Text("Save smart playlist") }
                    } else {
                        val group = list.access != null
                        Button(enabled = !busy && (group || !page?.entries.isNullOrEmpty()), onClick = { play(list, null) }) {
                            Text(if (list.access?.visibility == "private") "Play on my devices" else if (group) "Play together" else "Play all")
                        }
                        if ((screen.controls?.offlineDays?.toInt() ?: 0) > 0 && !page?.entries.isNullOrEmpty()) {
                            DownloadButton(libraries, null, false, list)
                        }
                        if (canEdit) {
                            TextButton(enabled = valid, onClick = {
                                send(CatalogListAction.Rename(list, name.trim()))
                            }) { Text("Rename") }
                            TextButton(enabled = !busy, onClick = {
                                if (confirming) send(CatalogListAction.Delete(list)) else confirming = true
                            }) { Text(if (confirming) "Confirm delete" else "Delete") }
                        }
                    }
                }
                LazyColumn(Modifier.weight(1f).fillMaxWidth()) {
                    if (list == null) {
                        itemsIndexed(page?.lists.orEmpty(), key = { _, row -> row.id }) { _, row ->
                            Row(Modifier.fillMaxWidth()) {
                                TextButton(enabled = !busy, modifier = Modifier.weight(1f),
                                    onClick = { send(CatalogListAction.Read(row)) }) {
                                    val suffix = if (row.imported) " · Imported" else if (row.rule != null || row.access?.smart == true) " · Smart" else ""
                                    val visibility = when (row.access?.visibility) {
                                        "shared" -> " · Shared"
                                        "public" -> " · Public"
                                        else -> ""
                                    }
                                    Text(row.name + suffix + visibility)
                                }
                                if (detail != null && !row.imported && row.access?.owner != false && row.rule == null) {
                                    TextButton(enabled = !busy, onClick = {
                                        send(CatalogListAction.Append(row, listOf(detail.summary.target)))
                                    }) { Text("Add") }
                                }
                            }
                        }
                    } else {
                        val entries = page?.entries.orEmpty()
                        itemsIndexed(entries, key = { _, row -> row.id }) { index, row ->
                            Row(Modifier.fillMaxWidth()) {
                                TextButton(enabled = !busy && row.title.available, modifier = Modifier.weight(1f),
                                    onClick = {
                                        if (list.access != null) picked = row.id
                                        else play(list, row.id)
                                    }) {
                                    Column {
                                        Text(row.title.title + if (row.title.available) "" else " · Unavailable")
                                        row.title.byline?.let { Text(it, style = MaterialTheme.typography.bodySmall) }
                                    }
                                }
                                if (canEdit && list.rule == null) {
                                    if (index > 0) TextButton(enabled = !busy, onClick = {
                                        send(CatalogListAction.Move(list, row.id, entries[index - 1].id))
                                    }) { Text("Up") }
                                    TextButton(enabled = !busy, onClick = {
                                        send(CatalogListAction.Remove(list, row.id))
                                    }) { Text("Remove") }
                                }
                            }
                        }
                    }
                    if (!busy && page?.lists.isNullOrEmpty() && list == null) item { Text("No playlists yet.") }
                    if (!busy && page?.entries.isNullOrEmpty() && list != null) item {
                        Text(if (list.access != null)
                            "The saved list is empty. You can still join a group in progress."
                            else "This playlist is empty.")
                    }
                }
                next?.let { more ->
                    TextButton(enabled = !busy, onClick = {
                        send(if (list == null) CatalogListAction.Index else CatalogListAction.Read(list), more)
                    }) { Text("Next page") }
                }
            }
        }
    }
}
