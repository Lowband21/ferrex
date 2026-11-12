package com.ferrex.android.ui.channels

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.Alignment
import androidx.compose.ui.unit.dp
import androidx.compose.ui.platform.LocalDensity
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey

internal typealias PhoneChannelArtwork = @Composable (ImageRequestKey?, String?, Modifier) -> Unit

@Composable
internal fun PhoneChannelTurnBoard(model: ChannelBoardReadModel, list: LazyListState, onBack: () -> Unit,
    onManage: () -> Unit, onPlay: () -> Unit, onNext: () -> Unit, onForecast: () -> Unit,
    artwork: PhoneChannelArtwork, recovery: @Composable () -> Unit, modifier: Modifier = Modifier,
    currentFence: ChannelFeatureFence? = null,
    onApplyUpcoming: ((String, List<String>) -> Unit)? = null, displayedRemotePlay: ChannelDisplayedRemotePlay? = null,
    onVisibleProgramme: (Set<String>) -> Unit = {}) {
    val board = model.board
    val publishVisible by rememberUpdatedState(onVisibleProgramme)
    LaunchedEffect(list, currentFence) {
        snapshotFlow { list.layoutInfo.visibleItemsInfo.mapNotNull { it.key as? String }.toSet() }
            .collect { publishVisible(it) }
    }
    DisposableEffect(currentFence) {
        val release = onVisibleProgramme
        onDispose { release(emptySet()) }
    }
    val selectedRemote = model.localPlay.reason == "channel_selected_destination_requires_companion"
    val remote = displayedRemotePlay?.takeIf { it.matches(currentFence, model) }
    Box(modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
    BoxWithConstraints(Modifier.widthIn(max = 960.dp).fillMaxSize()) {
    val expanded = maxWidth >= 760.dp * LocalDensity.current.fontScale.coerceAtLeast(1f)
    val next = board.future.firstOrNull().takeIf { expanded }
    LazyColumn(Modifier.fillMaxSize(), state = list, contentPadding = PaddingValues(20.dp), verticalArrangement = Arrangement.spacedBy(20.dp)) {
        item("heading") {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                ChannelHeading(board.title, "Channels", onBack) { TextButton(onManage, enabled = board.canEdit) { Text("Manage") } }
                Row(horizontalArrangement = Arrangement.spacedBy(16.dp), verticalAlignment = Alignment.CenterVertically) {
                    com.ferrex.android.ui.artwork.EntityArtwork(com.ferrex.android.core.artwork.ArtworkEntity("channel", board.channelId), board.title, Modifier.size(120.dp, 80.dp))
                    Column(Modifier.weight(1f)) {
                        Text(if (model is ChannelBoardReadModel.Personal) "Personal channel" else "Saved lineup", color = ChannelPhoneColors.Muted)
                        if(board.canEdit) com.ferrex.android.ui.artwork.EditArtworkButton(com.ferrex.android.core.artwork.ArtworkEntity("channel", board.channelId), board.title)
                    }
                }
                recovery()
            }
        }
        item("current") {
            Row(horizontalArrangement = Arrangement.spacedBy(20.dp), verticalAlignment = Alignment.Top) {
            Surface(modifier = Modifier.weight(1f), color = ChannelPhoneColors.Surface, shape = RoundedCornerShape(4.dp)) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text("Current turn", style = MaterialTheme.typography.labelLarge, color = ChannelPhoneColors.Muted)
                    val current = board.current?.items?.firstOrNull()
                    if (current != null) ChannelTurnItem(current, artwork, current = true)
                    else Text(when {
                        model is ChannelBoardReadModel.Finite && model.session?.status == FiniteSessionStatus.Exhausted -> "Lineup finished."
                        model is ChannelBoardReadModel.Personal && model.definition.sources.isEmpty() -> "No sources yet."
                        model is ChannelBoardReadModel.Personal && model.session?.status == PersonalSessionStatus.Waiting -> "Waiting for new episodes."
                        else -> "Ready to start."
                    }, style = MaterialTheme.typography.titleMedium)
                    Row(Modifier.widthIn(max = 480.dp).fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        val label = if (selectedRemote) "Play channel" else when (model.localPlay.action) {
                            ChannelLocalPlayAction.TakeOver -> "Play this channel here"
                            ChannelLocalPlayAction.Start -> if (model is ChannelBoardReadModel.Finite && model.session?.status == FiniteSessionStatus.Exhausted) "Start again" else "Play channel"
                            ChannelLocalPlayAction.Switch -> "Switch channel"
                            ChannelLocalPlayAction.RetryCurrent, ChannelLocalPlayAction.RetryRefusedLaunch -> "Retry playback"
                            else -> "Resume"
                        }
                        Button(onClick = { if (selectedRemote) remote?.stage(currentFence, model) else onPlay() },
                            enabled = if (selectedRemote) remote?.eligibleIdleTarget == true else model.localPlay.action != null,
                            colors = ButtonDefaults.buttonColors(containerColor = com.ferrex.android.ui.theme.ModernBrowseTheme.PlayAction, contentColor = ChannelPhoneColors.Canvas),
                            shape = RoundedCornerShape(4.dp), modifier = Modifier.weight(1f).heightIn(min = 48.dp)) {
                            Text(label)
                        }
                        ChannelButton("Next turn", model.canNextTurn && !selectedRemote, modifier = Modifier.weight(1f), onClick = onNext)
                    }
                    if (model.localPlay.reason == "channel_playback_owned_by_another_device") Text("Playing elsewhere.", color = ChannelPhoneColors.Muted)
                    if (selectedRemote && remote?.eligibleIdleTarget != true) Text("Use the selected player's controls.", color = ChannelPhoneColors.Muted)
                }
            }
            if (next != null) Surface(Modifier.weight(1f), color = ChannelPhoneColors.Raised, shape = RoundedCornerShape(4.dp)) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text("Next turn", style = MaterialTheme.typography.labelLarge, color = ChannelPhoneColors.Muted)
                    next.items.forEach { ChannelTurnItem(it, artwork, prominent = true) }
                    if (next.partial) Text("Partial turn", color = ChannelPhoneColors.Muted)
                }
            }
            }
        }
        val remainder = board.current?.items.orEmpty().drop(1)
        if (remainder.isNotEmpty()) item("remainder-title") { Text("This turn", style = MaterialTheme.typography.titleMedium) }
        items(remainder, key = { "current:${it.key}" }) { ChannelTurnItem(it, artwork); HorizontalDivider(color = ChannelPhoneColors.Raised) }
        if (model is ChannelBoardReadModel.Finite && model.session != null && onApplyUpcoming != null) item("edit-upcoming") {
            FiniteUpcomingEditor(model.session, onApplyUpcoming)
        }
        item("future-title") {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(if (next != null) "Later turns" else "Upcoming turns", style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                TextButton(onForecast) { Text("Refresh") }
            }
            if (board.forecastStale) Text("Forecast may have changed.", color = ChannelPhoneColors.Muted)
        }
        items(if (next != null) board.future.drop(1) else board.future, key = { "future:${it.key}" }) { turn ->
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                turn.items.forEach { ChannelTurnItem(it, artwork) }
                if (turn.partial) Text("Partial turn", color = ChannelPhoneColors.Muted)
                HorizontalDivider(color = ChannelPhoneColors.Raised)
            }
        }
        if (board.future.size <= (if (next != null) 1 else 0)) item("future-empty") { Text(if (next != null) "No later turns." else "No upcoming turns.", color = ChannelPhoneColors.Muted) }
        if (board.hasMore) item("more") { Text("More turns available.", color = ChannelPhoneColors.Muted) }
        if (model is ChannelBoardReadModel.Personal) item("sources") {
            Text("Sources", style = MaterialTheme.typography.titleMedium)
            Text("${model.definition.sources.size} ${if (model.definition.sources.size == 1) "source" else "sources"}", color = ChannelPhoneColors.Muted)
            TextButton(onManage) { Text("Sources and forecast") }
        }
    }
}
}
}
@Composable
internal fun ChannelTurnItem(item: ChannelItemPresentation, artwork: PhoneChannelArtwork, current: Boolean = false, prominent: Boolean = false) {
    Row(horizontalArrangement = Arrangement.spacedBy(16.dp), verticalAlignment = Alignment.CenterVertically) {
        artwork(item.posterId?.let { ImageRequestKey(it, BrowseImageCategory.Poster) }, item.seriesTitle ?: item.title,
            Modifier.width(if (current || prominent) 88.dp else 72.dp).aspectRatio(2f / 3f))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(item.seriesTitle ?: item.title, style = MaterialTheme.typography.titleMedium)
            if (item.seriesTitle != null) Text(listOfNotNull(item.episodeLabel, item.title).joinToString(" · "), style = MaterialTheme.typography.bodyMedium)
            else {
                item.episodeLabel?.let { Text(it, style = MaterialTheme.typography.bodyMedium) }
                if (item.mediaId.kind == "episode") Text("Series unavailable", color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
            }
            if (current) Text(channelTime(item.positionMs) + (item.durationMs?.let { " / ${channelTime(it)}" } ?: ""), color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
            Text(item.progressPolicy.phoneLabel(), color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
        }
    }
}

@Composable
private fun FiniteUpcomingEditor(session: FiniteChannelSession, onApply: (String, List<String>) -> Unit) {
    var draft by remember(session.id) { mutableStateOf<List<FiniteEntry>?>(null) }
    LaunchedEffect(session.lineup.id) { draft = null }
    val current = draft
    if (current == null) {
        if (session.lineup.entries.size > session.cursor + 1) TextButton(onClick = { draft = session.lineup.entries.drop(session.cursor + 1) }) { Text("Edit upcoming") }
        return
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("Upcoming lineup", style = MaterialTheme.typography.titleMedium)
        current.forEachIndexed { index, entry ->
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(entry.title, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                TextButton(enabled = index > 0, onClick = { draft = current.toMutableList().also { it.add(index - 1, it.removeAt(index)) } }) { Text("Up") }
                TextButton(enabled = index < current.lastIndex, onClick = { draft = current.toMutableList().also { it.add(index + 1, it.removeAt(index)) } }) { Text("Down") }
                TextButton(enabled = !entry.locked, onClick = { draft = current.filterIndexed { at, _ -> at != index } }) { Text("Remove") }
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Button(onClick = { onApply(session.lineup.id, current.map { it.occurrence_id }) }) { Text("Apply upcoming") }
            TextButton(onClick = { draft = null }) { Text("Cancel") }
        }
    }
}
