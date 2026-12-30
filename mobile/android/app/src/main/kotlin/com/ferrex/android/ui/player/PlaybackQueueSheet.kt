package com.ferrex.android.ui.player

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusable
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.itemsIndexed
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
import com.ferrex.android.core.playback.ChannelLineupAction
import com.ferrex.android.core.playback.ChannelPlayerStatus
import com.ferrex.android.core.playback.PlaybackQueueArtwork
import com.ferrex.android.ui.components.RemoteDialogFocus
import com.ferrex.android.ui.components.PhonePageColumn
import com.ferrex.android.ui.components.remoteFocusRing
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.components.FerrexAsyncImage
import com.ferrex.presentation.core.Queue
import com.ferrex.presentation.core.QueueEntry
import com.ferrex.presentation.core.QueueSource
import com.ferrex.presentation.core.QueueEntryStatus

/** The same occurrence rows serve local playback and followed-session Now Playing. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun PlaybackQueueSheet(queue: Queue, tv: Boolean, onDismiss: () -> Unit,
    onJump: (String) -> Unit, onPage: (Int) -> Unit, artwork: PlaybackQueueArtwork? = null,
    channelStatus: ChannelPlayerStatus? = null,
    onAdvance: ((ChannelLineupAction) -> Boolean)? = null,
    /** Only for what plays now. Null where nothing follows by itself. */
    stopsHere: Boolean = false, onStopHere: ((Boolean) -> Unit)? = null) {
    if (tv) {
        Dialog(onDismissRequest = onDismiss,
            properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
            BoxWithConstraints(Modifier.fillMaxSize().background(Color.Black.copy(alpha = .48f))) {
                Surface(Modifier.align(Alignment.CenterEnd).width((maxWidth * .48f).coerceIn(320.dp, 560.dp)).fillMaxHeight(),
                    color = MaterialTheme.colorScheme.surface) {
                    PlaybackQueueContent(queue, true, onDismiss, onJump, onPage, artwork, channelStatus, onAdvance, stopsHere, onStopHere)
                }
            }
        }
    } else {
        ModalBottomSheet(onDismissRequest = onDismiss, containerColor = MaterialTheme.colorScheme.surface,
            sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = queue.facts.source == QueueSource.CHANNEL)) {
            PlaybackQueueContent(queue, false, onDismiss, onJump, onPage, artwork, channelStatus, onAdvance, stopsHere, onStopHere)
        }
    }
}

internal fun QueueEntry.imageKey(): ImageRequestKey? {
    val locator = item.poster?.split(':', limit = 2) ?: return null
    if (locator.size != 2) return null
    return ImageRequestKey(locator[1], if (locator[0] == "episode") BrowseImageCategory.Episode else BrowseImageCategory.Poster)
}

@Composable
private fun PlaybackQueueContent(queue: Queue, tv: Boolean, onDismiss: () -> Unit,
    onJump: (String) -> Unit, onPage: (Int) -> Unit, artwork: PlaybackQueueArtwork?,
    channelStatus: ChannelPlayerStatus?, onAdvance: ((ChannelLineupAction) -> Boolean)?,
    stopsHere: Boolean, onStopHere: ((Boolean) -> Unit)?) {
    val channel = queue.facts.source == QueueSource.CHANNEL
    val action = channelStatus?.lineupAction?.takeIf {
        channel && it.key == queue.facts.currentKey && onAdvance != null && !channelStatus.moved && channelStatus.problem == null
    }
    var confirmEnd by remember(action) { mutableStateOf(false) }
    if (confirmEnd && action?.kind == ChannelLineupAction.Kind.SkipLast && channelStatus != null && onAdvance != null) {
        val cancel = remember { FocusRequester() }
        RemoteDialogFocus(tv, cancel)
        androidx.activity.compose.BackHandler { confirmEnd = false }
        Column(Modifier.fillMaxWidth().heightIn(max = 640.dp).verticalScroll(rememberScrollState()).padding(24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text("Skip the last title?", style = MaterialTheme.typography.titleLarge)
            queue.entries.firstOrNull { it.isCurrent }?.let { entry ->
                Text(entry.item.title, style = MaterialTheme.typography.titleMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            Text("Skipping ends this lineup without marking the title as watched.")
            Button(onClick = { confirmEnd = false }, modifier = Modifier.fillMaxWidth().focusRequester(cancel).remoteFocusRing(tv)) {
                Text("Cancel")
            }
            OutlinedButton(onClick = {
                confirmEnd = false
                if (onAdvance(action)) onDismiss()
            }, enabled = !channelStatus.sending && !channelStatus.pending, modifier = Modifier.fillMaxWidth().remoteFocusRing(tv)) {
                Text("Skip last title")
            }
            Spacer(Modifier.windowInsetsBottomHeight(WindowInsets.navigationBars))
        }
        return
    }
    val current = queue.entries.indexOfFirst { it.isCurrent }.coerceAtLeast(0)
    val list = rememberLazyListState(current)
    val focus = remember { FocusRequester() }
    var resolutions by remember(artwork) { mutableStateOf<Map<ImageRequestKey, ImageResolution>>(emptyMap()) }
    val keys = queue.entries.mapNotNull { it.imageKey() }.distinct()
    LaunchedEffect(keys, artwork) { resolutions = artwork?.resolve?.invoke(keys).orEmpty() }
    LaunchedEffect(queue.facts.currentKey, queue.offset) { if (queue.entries.isNotEmpty()) list.scrollToItem(current) }
    // A channel row is read-only. Start on Close so Select cannot advance accidentally.
    RemoteDialogFocus(tv && channel, focus)
    if (tv && !channel) LaunchedEffect(queue.offset, queue.facts.currentKey) { focus.requestFocus() }
    Column(Modifier.fillMaxWidth().heightIn(max = if (tv) 1600.dp else 640.dp).padding(if (tv) 24.dp else 16.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(queue.facts.title, style = MaterialTheme.typography.titleLarge, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text(when {
                    action?.kind == ChannelLineupAction.Kind.NextTurn -> "Next turn saves the rest for later."
                    channel -> "Channel lineup"
                    else -> "Play queue"
                },
                    style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            val close = if (tv && (channel || queue.entries.isEmpty())) Modifier.focusRequester(focus) else Modifier
            TextButton(onClick = onDismiss, modifier = close.remoteFocusRing(tv && channel)) { Text("Close") }
        }
        if (channel && channelStatus != null) {
            Spacer(Modifier.height(8.dp))
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Box(Modifier.weight(1f)) { ChannelLineupInformation(channelStatus) }
                if (action != null && onAdvance != null) {
                    val label = when (action.kind) {
                        ChannelLineupAction.Kind.NextTurn -> "Next turn"
                        ChannelLineupAction.Kind.SkipLast -> "Skip last title"
                        ChannelLineupAction.Kind.NextTitle -> "Next title"
                    }
                    OutlinedButton(onClick = {
                        if (action.kind == ChannelLineupAction.Kind.SkipLast) confirmEnd = true
                        else if (onAdvance(action)) onDismiss()
                    },
                        enabled = !channelStatus.sending && !channelStatus.pending,
                        modifier = Modifier.remoteFocusRing(tv)) { Text(label) }
                }
            }
        }
        if (onStopHere != null && !channel) FilterChip(selected = stopsHere, onClick = { onStopHere(!stopsHere) },
            label = { Text("Stop after this episode") }, modifier = Modifier.padding(top = 4.dp).remoteFocusRing(tv))
        Spacer(Modifier.height(12.dp))
        if (queue.entries.isEmpty()) Text("Lineup is not available yet.", color = MaterialTheme.colorScheme.onSurfaceVariant)
        val entries: LazyListScope.() -> Unit = {
            itemsIndexed(queue.entries, key = { _, row -> row.item.key }) { index, row ->
                QueueRow(row, tv, resolutions[row.imageKey()], artwork,
                    if (tv && !channel && index == current) Modifier.focusRequester(focus) else Modifier,
                    number = if (channel) queue.offset.toInt() + index + 1 else null,
                    onClick = { onJump(row.item.key) })
            }
        }
        val viewport = Modifier.weight(1f, fill = false)
        val spacing = Arrangement.spacedBy(4.dp)
        if (tv) LazyColumn(viewport, list, verticalArrangement = spacing, content = entries)
        else PhonePageColumn(viewport, list, verticalArrangement = spacing, content = entries)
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
    modifier: Modifier, number: Int?, onClick: () -> Unit) {
    val status = when {
        number == null -> row.statusLabel
        row.status == QueueEntryStatus.PLAYED -> "Earlier"
        row.status == QueueEntryStatus.UPCOMING && !row.item.available -> "Preview"
        else -> row.statusLabel
    }
    var focused by remember { mutableStateOf(false) }
    Surface(modifier.fillMaxWidth().onFocusChanged { focused = it.isFocused }
        .then(if (row.locked) Modifier.focusable() else Modifier.clickable(role = Role.Button, onClick = onClick))
        .semantics { stateDescription = status },
        color = if (row.isCurrent) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surface,
        border = if (focused) BorderStroke(2.dp, MaterialTheme.colorScheme.primary) else null) {
        Row(Modifier.padding(12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            val poster = Modifier.width(if (tv) 60.dp else 48.dp).aspectRatio(2f / 3f)
            if (number != null && (artwork == null || row.imageKey() == null)) {
                Surface(modifier = Modifier.size(if (tv) 52.dp else 40.dp), shape = MaterialTheme.shapes.medium,
                    color = MaterialTheme.colorScheme.surfaceVariant) {
                    Box(contentAlignment = Alignment.Center) {
                        Text(number.toString().padStart(2, '0'), style = MaterialTheme.typography.titleMedium)
                    }
                }
            } else if (artwork != null) FerrexAsyncImage(image, artwork.imageLoader, contentDescription = null, modifier = poster)
            else Box(poster.background(MaterialTheme.colorScheme.surfaceVariant))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (row.item.subtitle.isNotBlank()) Text(row.item.subtitle, style = MaterialTheme.typography.labelMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text(row.item.title, style = MaterialTheme.typography.bodyLarge.copy(fontSize = if (tv) 20.sp else 16.sp),
                    maxLines = 2, overflow = TextOverflow.Ellipsis)
                val caption = if (number != null && artwork != null && row.imageKey() != null) "$number  ·  $status" else status
                Text(caption, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.primary)
                if (row.isCurrent && row.progressBp != null) LinearProgressIndicator(
                    progress = { row.progressBp!!.toFloat() / 10_000f }, modifier = Modifier.fillMaxWidth().height(3.dp),
                    color = ModernBrowseTheme.Progress)
            }
        }
    }
}
