package com.ferrex.android.ui.companion

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.remote.WatchParty
import com.ferrex.android.ui.theme.ModernBrowseTheme as T
import com.ferrex.remote.core.*

internal enum class PartyPanel { People, Queue, Find, Results, Choice }

/** Transient navigation belongs to the open dialog. Only the Rust room holds the queue. */
@Stable
internal class PartyPages(offered: PartyResult?) {
    var page by mutableStateOf(if (offered == null) PartyPanel.People else PartyPanel.Choice)
    var query by mutableStateOf("")
    var choice by mutableStateOf(offered)
    var submitted by mutableStateOf(false)
    var restoredPage by mutableStateOf<PartyPage?>(null)
    var focus by mutableStateOf<String?>(null)
    private var titles: PartyPage? = null
    private var origin: PartyPanel? = null
    private var channels = false
    private var playlist = false

    fun people() { page = PartyPanel.People; focus = null }
    fun queue() { page = PartyPanel.Queue; focus = null; restoredPage = null; titles = null }
    fun find() { page = PartyPanel.Find; focus = null }
    fun select(result: PartyResult, caller: String) {
        origin = page
        focus = caller
        choice = result
        page = PartyPanel.Choice
    }
    fun search(party: WatchParty, catalog: PartyCatalog, offset: UInt = 0u, parent: PartyPage? = null) {
        if (catalog is PartyCatalog.Titles && catalog.query.isBlank()) return
        if (catalog !is PartyCatalog.Episodes || parent != null) titles = parent
        restoredPage = null
        channels = catalog == PartyCatalog.Channels
        playlist = catalog is PartyCatalog.Playlist
        page = PartyPanel.Results
        focus = null
        party.find(catalog, offset)
    }
    fun back(): Boolean {
        when (page) {
            PartyPanel.People -> return false
            PartyPanel.Queue -> people()
            PartyPanel.Find -> queue()
            PartyPanel.Results -> {
                focus = null
                val previous = titles
                if (previous != null) {
                    titles = null
                    restoredPage = previous
                } else if (playlist) people() else if (channels) queue() else find()
            }
            PartyPanel.Choice -> page = origin ?: return false
        }
        return true
    }
}

@Composable
internal fun Programme(party: WatchParty, state: PartyView, room: PartySnapshot, pages: PartyPages,
    tv: Boolean, focus: FocusRequester) {
    val programme = room.programme ?: return
    val host = room.code != null
    val full = Modifier.fillMaxWidth()
    fun initial(condition: Boolean) = if (condition && tv) Modifier.focusRequester(focus) else Modifier
    if (state.reconnecting) { Text("Reconnecting…", color = T.Muted); return }
    when (pages.page) {
        PartyPanel.Queue -> {
            val selected = pages.focus?.takeIf { id -> programme.queue.any { it.id == id } }
            Row(full, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                PartyAction("Find a title", Modifier.weight(1f).then(initial(selected == null)).testTag("party-find"),
                    primary = true, onClick = pages::find)
                PartyAction("Channels", Modifier.weight(1f).testTag("party-channels")) {
                    pages.search(party, PartyCatalog.Channels)
                }
            }
            programme.channel?.let { Text("Channel · $it", color = T.Teal) }
            room.media?.let { Text("Now playing · ${it.title}", color = T.Text) }
            Text(when {
                programme.queue.isEmpty() -> "The queue is empty. Anyone can add a title. The host chooses when to start."
                host -> "Select a title to play, move or remove it. The queue advances when playback finishes."
                else -> "Everyone can add titles. The host manages the order."
            }, color = T.Muted)
            programme.queue.forEachIndexed { index, item ->
                key(item.id) {
                    val title = item.title ?: "Unavailable title"
                    PartyAction("${index + 1}  ·  ${if (item.channel) "Channel · " else ""}$title",
                        full.then(initial(selected == item.id)).testTag("party-entry-${item.id}")) {
                        pages.select(PartyResult(PartyChoice.Queued(item.id), title), item.id)
                    }
                }
            }
        }
        PartyPanel.Find -> {
            fun search() = pages.search(party, PartyCatalog.Titles(pages.query.trim()))
            Text("Find a movie, series or episode", color = T.Text, fontSize = 18.sp)
            if (tv) {
                Text(pages.query.ifBlank { "Enter a title" }, color = T.Text, fontSize = 22.sp)
                "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".chunked(9).forEach { row ->
                    Row(full, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        row.forEach { c ->
                            PartyAction(c.toString(), Modifier.weight(1f).then(initial(c == 'A')).testTag("party-letter-$c")) {
                                if (pages.query.length < 128) pages.query += c
                            }
                        }
                    }
                }
                Row(full, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    PartyAction("Space", Modifier.weight(1f)) { if (pages.query.length < 128) pages.query += " " }
                    PartyAction("Delete", Modifier.weight(1f)) { pages.query = pages.query.dropLast(1) }
                    PartyAction("Search", Modifier.weight(1f).testTag("party-search"), primary = true, onClick = ::search)
                }
            } else {
                OutlinedTextField(value = pages.query, onValueChange = { pages.query = it.take(128) },
                    modifier = full.testTag("party-query"), label = { Text("Title") }, singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                    keyboardActions = KeyboardActions(onSearch = { search() }),
                    colors = OutlinedTextFieldDefaults.colors(focusedTextColor = T.Text, unfocusedTextColor = T.Text,
                        focusedLabelColor = T.Teal, unfocusedLabelColor = T.Muted, cursorColor = T.Teal, focusedBorderColor = T.Teal))
                PartyAction("Search", full.testTag("party-search"), primary = true, onClick = ::search)
            }
        }
        PartyPanel.Results -> {
            if (state.searching) { Text("Finding titles…", color = T.Muted); return }
            val result = pages.restoredPage ?: state.page ?: return
            val heading = when (val source = result.catalog) {
                PartyCatalog.Channels -> "Your channels"
                is PartyCatalog.Playlist -> "Group playlist"
                is PartyCatalog.Titles -> "Results for “${source.query}”"
                is PartyCatalog.Episodes -> "Choose an episode"
            }
            Text(heading, fontWeight = FontWeight.SemiBold, fontSize = 19.sp, modifier = Modifier.semantics { heading() })
            if (result.results.isEmpty()) Text(when (result.catalog) {
                PartyCatalog.Channels -> "No saved channels are available on this account."
                is PartyCatalog.Playlist -> "No tracks are available on this page."
                else -> "No playable titles found. Try another search."
            }, color = T.Muted)
            result.results.forEachIndexed { index, item ->
                val series = item.choice as? PartyChoice.Series
                val tag = "party-result-$index"
                val selected = pages.focus?.let { it == tag } ?: (index == 0)
                val playing = (item.choice as? PartyChoice.Queued)?.entry?.let { it == programme.live?.playlist?.entry } == true
                val suffix = if (playing) " · Now playing" else if (series == null) "" else " · Episodes ›"
                PartyAction(item.title + suffix, full.then(initial(selected)).testTag(tag)) {
                    if (result.catalog is PartyCatalog.Playlist) party.requestTrack(item, result)
                    else if (series != null) pages.search(party, PartyCatalog.Episodes(series.series), parent = result)
                    else pages.select(item, tag)
                }
            }
            if (result.offset > 0u) PartyAction("Previous page", full) {
                pages.search(party, result.catalog, result.offset - minOf(result.offset, 12u))
            }
            if (result.more) PartyAction("Next page", full) { pages.search(party, result.catalog, result.offset + 12u) }
        }
        PartyPanel.Choice -> {
            val selected = pages.choice ?: return
            Text(selected.title, fontWeight = FontWeight.SemiBold, fontSize = 21.sp, modifier = Modifier.semantics { heading() })
            if (state.choosing) { Text("Checking access on every screen…", color = T.Muted); return }
            val entry = selected.choice as? PartyChoice.Queued
            val index = programme.queue.indexOfFirst { it.id == entry?.entry }
            if (entry != null && index < 0) { Text("That title is no longer in the queue.", color = T.Muted); return }
            if (selected.choice is PartyChoice.Channel || programme.queue.getOrNull(index)?.channel == true) {
                Text("This party uses its own copy of the channel lineup.", color = T.Muted)
            }
            fun choose(play: Boolean) { party.choose(selected.choice, play); pages.submitted = true }
            if (host) PartyAction("Play for everyone", full.then(initial(entry != null)).testTag("party-play-now"), primary = true) { choose(true) }
            if (entry == null) {
                PartyAction("Add to queue", full.then(initial(true)).testTag("party-add")) { choose(false) }
            } else if (host) {
                fun edit(change: PartyEdit) {
                    party.edit(entry.entry, change)
                    if (change == PartyEdit.REMOVE) pages.queue() else pages.back()
                }
                if (index > 0) PartyAction("Move up", full.testTag("party-earlier")) { edit(PartyEdit.EARLIER) }
                if (index < programme.queue.lastIndex) PartyAction("Move down", full.testTag("party-later")) { edit(PartyEdit.LATER) }
                PartyAction("Remove from queue", full.testTag("party-remove")) { edit(PartyEdit.REMOVE) }
            } else Text("The host controls playback order.", color = T.Muted)
        }
        PartyPanel.People -> Unit
    }
}
