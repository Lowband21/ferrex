package com.ferrex.android.ui.player

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.playback.PlaybackQueueArtwork
import com.ferrex.android.ui.components.FerrexAsyncImage
import com.ferrex.presentation.core.Queue
import com.ferrex.presentation.core.QueueEntry
import com.ferrex.presentation.core.QueueSource

/** Local Now Playing uses the same fenced controls and queue as the full player. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun LocalNowPlayingSheet(queue: Queue, playing: Boolean, onDismiss: () -> Unit,
    onPrevious: () -> Unit, onPlayPause: () -> Unit, onNext: () -> Unit,
    onOpenQueue: () -> Unit, onDevices: (() -> Unit)?) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(Modifier.fillMaxWidth().padding(20.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            Text("Now Playing", style = MaterialTheme.typography.titleLarge)
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(queue.facts.title, style = MaterialTheme.typography.labelLarge)
                queue.entries.firstOrNull { it.isCurrent }?.let { current ->
                    Text(current.item.title, style = MaterialTheme.typography.titleMedium)
                    Text(current.item.subtitle, style = MaterialTheme.typography.bodyMedium)
                }
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
                TextButton(enabled = queue.canPrevious, onClick = onPrevious) { Text("Previous") }
                TextButton(onClick = onPlayPause) { Text(if (playing) "Pause" else "Play") }
                TextButton(enabled = queue.canNext, onClick = onNext) { Text("Next") }
            }
            OutlinedButton(onClick = onOpenQueue, modifier = Modifier.fillMaxWidth().heightIn(min = 56.dp)) {
                Text(queue.upNextLabel, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            onDevices?.let { action -> TextButton(onClick = action) { Text("Devices") } }
            Spacer(Modifier.windowInsetsBottomHeight(WindowInsets.navigationBars))
        }
    }
}

/** The same occurrence rows serve local playback and followed-session Now Playing. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun PlaybackQueueSheet(queue: Queue, tv: Boolean, onDismiss: () -> Unit,
    onJump: (String) -> Unit, onPage: (Int) -> Unit, artwork: PlaybackQueueArtwork? = null,
    channelStatus: com.ferrex.android.core.playback.ChannelPlayerStatus? = null) {
    if (tv) {
        Dialog(onDismissRequest = onDismiss,
            properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
            BoxWithConstraints(Modifier.fillMaxSize().background(Color.Black.copy(alpha = .48f))) {
                Surface(Modifier.align(Alignment.CenterEnd).width((maxWidth * .48f).coerceIn(320.dp, 560.dp)).fillMaxHeight(),
                    color = MaterialTheme.colorScheme.surface) {
                    PlaybackQueueContent(queue, true, onDismiss, onJump, onPage, artwork, channelStatus)
                }
            }
        }
    } else {
        ModalBottomSheet(onDismissRequest = onDismiss, containerColor = MaterialTheme.colorScheme.surface) {
            PlaybackQueueContent(queue, false, onDismiss, onJump, onPage, artwork, channelStatus)
        }
    }
}

private fun QueueEntry.imageKey(): ImageRequestKey? {
    val locator = item.poster?.split(':', limit = 2) ?: return null
    if (locator.size != 2) return null
    return ImageRequestKey(locator[1], if (locator[0] == "episode") BrowseImageCategory.Episode else BrowseImageCategory.Poster)
}

@Composable
private fun PlaybackQueueContent(queue: Queue, tv: Boolean, onDismiss: () -> Unit,
    onJump: (String) -> Unit, onPage: (Int) -> Unit, artwork: PlaybackQueueArtwork?,
    channelStatus: com.ferrex.android.core.playback.ChannelPlayerStatus?) {
    val current = queue.entries.indexOfFirst { it.isCurrent }.coerceAtLeast(0)
    val list = rememberLazyListState(current)
    val focus = remember { FocusRequester() }
    var resolutions by remember(artwork) { mutableStateOf<Map<ImageRequestKey, ImageResolution>>(emptyMap()) }
    val keys = queue.entries.mapNotNull { it.imageKey() }.distinct()
    LaunchedEffect(keys, artwork) { resolutions = artwork?.resolve?.invoke(keys).orEmpty() }
    LaunchedEffect(queue.facts.currentKey, queue.offset) { if (queue.entries.isNotEmpty()) list.scrollToItem(current) }
    if (tv) LaunchedEffect(queue.offset, queue.facts.currentKey) { focus.requestFocus() }
    Column(Modifier.fillMaxWidth().heightIn(max = if (tv) 1600.dp else 640.dp).padding(if (tv) 24.dp else 16.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(queue.facts.title, style = MaterialTheme.typography.titleLarge, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text(if (queue.facts.source == QueueSource.CHANNEL) "Channel lineup" else "Play queue",
                    style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            TextButton(onClick = onDismiss, modifier = if (tv && queue.entries.isEmpty()) Modifier.focusRequester(focus) else Modifier) { Text("Close") }
        }
        channelStatus?.let { channel ->
            Spacer(Modifier.height(12.dp))
            ChannelLineupInformation(channel)
        }
        Spacer(Modifier.height(16.dp))
        if (queue.entries.isEmpty()) Text("Lineup is not available yet.", color = MaterialTheme.colorScheme.onSurfaceVariant)
        LazyColumn(state = list, modifier = Modifier.weight(1f, fill = false), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            items(queue.entries, key = { it.item.key }) { row ->
                QueueRow(row, tv, resolutions[row.imageKey()], artwork,
                    if (tv && row == queue.entries.getOrNull(current)) Modifier.focusRequester(focus) else Modifier,
                    onClick = { onJump(row.item.key) })
            }
        }
        if (queue.offset > 0u || queue.offset + queue.entries.size.toUInt() < queue.facts.totalEntries) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                TextButton(enabled = queue.offset > 0u, onClick = { onPage((queue.offset.toInt() - 256).coerceAtLeast(0)) }) { Text("Earlier") }
                TextButton(enabled = queue.offset + queue.entries.size.toUInt() < queue.facts.totalEntries,
                    onClick = { onPage(queue.offset.toInt() + 256) }) { Text("Later") }
            }
        }
        Spacer(Modifier.windowInsetsBottomHeight(WindowInsets.navigationBars))
    }
}

@Composable
private fun QueueRow(row: QueueEntry, tv: Boolean, image: ImageResolution?, artwork: PlaybackQueueArtwork?,
    modifier: Modifier, onClick: () -> Unit) {
    var focused by remember { mutableStateOf(false) }
    Surface(modifier.fillMaxWidth().onFocusChanged { focused = it.isFocused }
        .then(if (row.locked) Modifier.focusable() else Modifier.clickable(role = Role.Button, onClick = onClick))
        .semantics { stateDescription = row.statusLabel },
        color = if (row.isCurrent) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surface,
        border = if (focused) BorderStroke(2.dp, MaterialTheme.colorScheme.primary) else null) {
        Row(Modifier.padding(12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            val poster = Modifier.width(if (tv) 60.dp else 48.dp).aspectRatio(2f / 3f)
            if (artwork != null) FerrexAsyncImage(image, artwork.imageLoader, contentDescription = null, modifier = poster)
            else Box(poster.background(MaterialTheme.colorScheme.surfaceVariant))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(row.item.subtitle, style = MaterialTheme.typography.labelMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text(row.item.title, style = MaterialTheme.typography.bodyLarge.copy(fontSize = if (tv) 20.sp else 16.sp),
                    maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text(row.statusLabel, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.primary)
                if (row.isCurrent && row.progressBp != null) LinearProgressIndicator(
                    progress = { row.progressBp!!.toFloat() / 10_000f }, modifier = Modifier.fillMaxWidth().height(3.dp))
            }
        }
    }
}
