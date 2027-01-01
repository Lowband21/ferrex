@file:OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)

package com.ferrex.android.ui.broadcast

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.broadcast.*
import com.ferrex.android.core.channels.ChannelBinding
import com.ferrex.android.ui.channels.channelFocus
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FerrexStatusAction
import com.ferrex.android.ui.components.remoteFocusRing
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import kotlinx.serialization.json.*

internal fun clock(at: Long, pattern: String = "EEE d MMM  HH:mm"): String =
    Instant.ofEpochSecond(at)
        .atZone(ZoneId.systemDefault())
        .format(DateTimeFormatter.ofPattern(pattern))

internal fun localDay(at: Long) =
    Instant.ofEpochSecond(at).atZone(ZoneId.systemDefault()).toLocalDate()

internal fun bytes(n: Long) =
    if (n < 1073741824) "%.0f MiB".format(n / 1048576.0) else "%.1f GiB".format(n / 1073741824.0)

internal fun status(s: String) =
    when (s) {
        "recording" -> "Recording now"
        "deleted" -> "Trash"
        "finalizing" -> "Finishing"
        else -> s.replaceFirstChar { it.uppercaseChar() }
    }

@Composable
internal fun BroadcastEntry(select: (BroadcastTab) -> Unit) {
    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        FilledTonalButton({ select(BroadcastTab.Guide) }, modifier = Modifier.channelFocus()) {
            Text("Live TV")
        }
        OutlinedButton({ select(BroadcastTab.Library) }, modifier = Modifier.channelFocus()) {
            Text("Recordings")
        }
    }
}

@Composable
private fun PhoneNavigation(b: Browser, child: Boolean, leave: () -> Unit) {
    if (b.draft != null) {
        TextButton({ b.back(leave) }) {
            Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = null)
            Spacer(Modifier.width(6.dp))
            Text("Back")
        }
        return
    }
    FlowRow(horizontalArrangement = Arrangement.spacedBy(2.dp)) {
        IconButton({ b.back(leave) }) {
            Icon(Icons.AutoMirrored.Filled.ArrowBack, if (child) "Back" else "Your channels")
        }
        for (page in BroadcastTab.entries) {
            val selected = b.tab == page
            TextButton(
                { b.select(page) },
                modifier =
                    Modifier.semantics {
                        this.selected = selected
                        role = Role.Tab
                    },
                colors =
                    ButtonDefaults.textButtonColors(
                        containerColor =
                            if (selected) MaterialTheme.colorScheme.primaryContainer
                            else Color.Transparent,
                        contentColor =
                            if (selected) MaterialTheme.colorScheme.onPrimaryContainer
                            else MaterialTheme.colorScheme.onSurfaceVariant,
                    ),
                contentPadding = PaddingValues(horizontal = 8.dp),
            ) {
                Text(page.title)
            }
        }
        IconButton({ b.refresh() }, enabled = !b.busy) {
            Icon(Icons.Default.Refresh, "Refresh")
        }
    }
}

@OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class)
@Composable
internal fun BroadcastScreen(
    transport: BroadcastTransport,
    binding: ChannelBinding,
    tab: BroadcastTab,
    television: Boolean,
    play: PlayRecorded,
    leave: () -> Unit,
    modifier: Modifier = Modifier,
) {
    key(transport, binding) {
        val scope = rememberCoroutineScope()
        val b = remember { Browser(transport.session(binding), scope, tab) }
        DisposableEffect(b) { onDispose { b.attached = false } }
        LaunchedEffect(b) {
            b.refresh()
            while (isActive) {
                delay(if (!b.refreshFailed && b.guide?.initializing != false) 3_000L else 20_000L)
                if (
                    !b.busy &&
                        !b.loading &&
                        b.playing == null &&
                        b.draft == null &&
                        b.confirmation == null
                )
                    b.refresh(automatic = true)
            }
        }
        BackHandler { b.back(leave) }
        val shelf = rememberLazyListState()
        val detail = rememberLazyListState()
        val editing = b.draft
        val child = editing != null || b.station != null || b.recording != null
        val state = if (child) detail else shelf
        val restore = remember { FocusRequester() }
        val first = remember { FocusRequester() }
        val input = LocalInputModeManager.current
        var focusOnOpen by remember { mutableStateOf(television && tab == BroadcastTab.Guide) }
        LaunchedEffect(b.tab, b.query, b.filter, b.category) {
            b.guideSelection = null
            shelf.scrollToItem(0)
        }
        // The lineup can arrive after the shell. Pick a target here, but wait
        // for its lazy row to compose before requesting remote focus.
        LaunchedEffect(b.tab, child, b.guide?.channels?.isNotEmpty()) {
            if (!focusOnOpen || child || b.tab != BroadcastTab.Guide) return@LaunchedEffect
            val guide = b.guide ?: return@LaunchedEffect
            val channel = guide.channels.firstOrNull() ?: return@LaunchedEffect
            b.guideSelection =
                channel.id to channel.programmes.firstOrNull { it.end > guide.now }?.id
        }
        LaunchedEffect(
            b.tab,
            b.station,
            b.airing,
            b.recording,
            b.draft?.request,
            b.filter,
            b.category,
            b.query,
        ) {
            if (child) detail.scrollToItem(0)
            if (television) {
                input.requestInputMode(InputMode.Keyboard)
                if (focusOnOpen) {
                    // A frame can run before the lazy navigation buttons exist.
                    // Give the remote a starting point while waiting for the guide.
                    snapshotFlow { shelf.layoutInfo.visibleItemsInfo.any { it.key == "navigation" } }
                        .first { it }
                    if (focusOnOpen && b.guideSelection == null) first.requestFocus()
                    return@LaunchedEffect
                }
                withFrameNanos {}
                val returned =
                    !child &&
                        b.tab == BroadcastTab.Guide &&
                        b.guideSelection != null &&
                        runCatching {
                                restore.requestFocus()
                                true
                            }
                            .getOrDefault(false)
                if (!returned) runCatching { first.requestFocus() }
            }
        }
        val selected = b.guide?.channels?.firstOrNull { it.id == b.station }
        val programme = selected?.programmes?.firstOrNull { it.id == b.airing }
        val item = b.schedule?.recordings?.firstOrNull { it.id == b.recording }
        val gap = if (television) 12.dp else 10.dp
        Surface(
            modifier.fillMaxSize().onPreviewKeyEvent {
                focusOnOpen = false
                false
            },
            color = MaterialTheme.colorScheme.background,
        ) {
            LazyColumn(
                state = state,
                modifier = Modifier.fillMaxSize(),
                contentPadding =
                    PaddingValues(start = 20.dp, end = 20.dp, top = 12.dp, bottom = 100.dp),
                verticalArrangement = Arrangement.spacedBy(gap),
            ) {
                item("navigation") {
                    if (!television) PhoneNavigation(b, child, leave)
                    else
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            OutlinedButton(
                                { b.back(leave) },
                                modifier =
                                    Modifier.focusRequester(first).remoteFocusRing(television),
                            ) {
                                Text(if (child) "Back" else "Your channels")
                            }
                            if (editing == null) {
                                BroadcastTab.entries.forEach { t ->
                                    FilterChip(
                                        selected = b.tab == t,
                                        onClick = { b.select(t) },
                                        label = { Text(t.title) },
                                        modifier = Modifier.channelFocus(),
                                    )
                                }
                                TextButton(
                                    { b.refresh() },
                                    enabled = !b.busy,
                                    modifier = Modifier.channelFocus(),
                                ) {
                                    Text("Refresh")
                                }
                            }
                        }
                }
                when {
                    editing != null -> item { Editor(b, editing, television) }
                    b.recording != null ->
                        item { if (item != null) RecordingPage(b, item, play) else Unavailable() }
                    b.station != null -> {
                        item {
                            if (selected != null) StationPage(b, selected, programme)
                            else Unavailable()
                        }
                        if (selected != null && b.airing == null) {
                            if (selected.programmes.isEmpty())
                                item {
                                    Text(
                                        "No guide information for this time. You can still watch or set a timer."
                                    )
                                }
                            items(selected.programmes, key = { it.id }) { p ->
                                AiringCard(
                                    p,
                                    b.planned[p.id],
                                    b.guide?.now ?: 0,
                                    Modifier.fillMaxWidth(),
                                ) {
                                    b.airing = p.id
                                }
                            }
                        } else if (programme == null && b.airing != null) item { Unavailable() }
                    }
                    b.tab == BroadcastTab.Guide -> {
                        item("guide-tools") { GuideTools(b, television) }
                        val g = b.guide
                        if (g != null) {
                            if (g.sources.isEmpty())
                                item {
                                    Text(
                                        if (g.hasRecorder)
                                            "No live sources available. Open Recordings to see saved programmes."
                                        else
                                            "No live sources available. Ask the administrator to configure Live TV and grant access."
                                    )
                                }
                            else if (g.channels.isEmpty())
                                item {
                                    Text(
                                        if (g.initializing) "Loading channels and programmes…"
                                        else "No channels match these filters."
                                    )
                                }
                            items(g.channels, key = { it.id }) { ch ->
                                GuideRow(b, g, ch, television, restore)
                                if (focusOnOpen && b.guideSelection?.first == ch.id) {
                                    LaunchedEffect(restore) {
                                        input.requestInputMode(InputMode.Keyboard)
                                        withFrameNanos {}
                                        if (focusOnOpen && b.guideSelection?.first == ch.id) {
                                            restore.requestFocus()
                                            focusOnOpen = false
                                        }
                                    }
                                }
                            }
                            item { Pager(b, g) }
                        }
                    }
                    b.tab == BroadcastTab.Library -> {
                        val r = b.schedule
                        if (r != null) {
                            val selected =
                                r.recordings.filter {
                                    if (it.shared && b.filter == ListFilter.Attention)
                                        return@filter false
                                    b.filter.includes(it.status) ||
                                        (b.filter == ListFilter.Attention &&
                                            it.problem != null &&
                                            it.status != "deleted" &&
                                            it.status != "cancelled")
                                }
                            val categories =
                                if (b.filter == ListFilter.Saved)
                                    selected.map { it.programme.genre }.distinct().sorted()
                                else emptyList()
                            val category =
                                b.category?.takeIf { categories.size > 1 && it in categories }
                            item {
                                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                        ListFilter.entries.forEach { f ->
                                            FilterChip(
                                                b.filter == f,
                                                {
                                                    b.filter = f
                                                    b.category = null
                                                },
                                                { Text(f.title) },
                                                modifier = Modifier.channelFocus(),
                                            )
                                        }
                                    }
                                    if (categories.size > 1)
                                        FlowRow(
                                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                                        ) {
                                            FilterChip(
                                                category == null,
                                                { b.category = null },
                                                { Text("All programmes") },
                                                modifier = Modifier.channelFocus(),
                                            )
                                            categories.forEach { kind ->
                                                val label =
                                                    when (kind) {
                                                        "film" -> "Films"
                                                        "sport" -> "Sports"
                                                        else -> status(kind)
                                                    }
                                                FilterChip(
                                                    category == kind,
                                                    { b.category = kind },
                                                    { Text(label) },
                                                    modifier = Modifier.channelFocus(),
                                                )
                                            }
                                        }
                                    val disk = r.storage
                                    Text(
                                        bytes(disk.used) +
                                            " of " +
                                            bytes(disk.quota) +
                                            " used   ·   " +
                                            bytes(disk.available) +
                                            " available",
                                        style = MaterialTheme.typography.bodyMedium,
                                    )
                                    Text(
                                        "Trash is kept for " + disk.trash_hours + " hours.",
                                        style = MaterialTheme.typography.bodyMedium,
                                    )
                                    disk.problem?.let {
                                        Text(it, color = MaterialTheme.colorScheme.error)
                                    }
                                }
                            }
                            val rows = selected.filter {
                                category == null || it.programme.genre == category
                            }
                            if (rows.isEmpty())
                                item {
                                    Text(
                                        when (b.filter) {
                                            ListFilter.All ->
                                                "No recordings here yet. Schedule one in Live TV."
                                            ListFilter.Saved ->
                                                "Finished recordings will appear here."
                                            ListFilter.Upcoming ->
                                                "There are no upcoming recordings."
                                            ListFilter.Attention -> "No recording needs attention."
                                            ListFilter.Trash -> "Trash is empty."
                                        }
                                    )
                                }
                            items(rows, key = { it.id }) { job ->
                                Card(
                                    onClick = { b.recording = job.id },
                                    modifier = Modifier.fillMaxWidth(),
                                ) {
                                    Column(
                                        Modifier.padding(16.dp),
                                        verticalArrangement = Arrangement.spacedBy(5.dp),
                                    ) {
                                        val flag =
                                            if (job.shared) "   ·   Shared"
                                            else if (job.permanent) "   ·   In library"
                                            else if (job.protected) "   ·   Protected" else ""
                                        Text(
                                            status(job.status) +
                                                flag +
                                                "   ·   " +
                                                job.station +
                                                "   ·   " +
                                                clock(job.start),
                                            color = MaterialTheme.colorScheme.primary,
                                        )
                                        Text(
                                            job.programme.label,
                                            style = MaterialTheme.typography.titleMedium,
                                        )
                                        job.problem?.let { Text(it) }
                                    }
                                }
                            }
                        } else if (!b.showLoading) item { Unavailable() }
                    }
                    else -> {
                        val rules = b.schedule?.rules.orEmpty()
                        if (rules.isEmpty() && !b.showLoading)
                            item { Text("Set a timer or record a series from the guide.") }
                        items(rules, key = { it.id }) { rule ->
                            Card(
                                onClick = { b.edit(rule) },
                                modifier = Modifier.fillMaxWidth().channelFocus(),
                            ) {
                                Column(Modifier.padding(16.dp)) {
                                    Text(rule.title, style = MaterialTheme.typography.titleMedium)
                                    Text(
                                        (if (rule.newOnly) "New episodes only"
                                        else status(rule.kind)) +
                                            "   ·   Priority " +
                                            rule.options.priority
                                    )
                                    rule.problem?.let { Text(it) }
                                }
                            }
                        }
                    }
                }
            }
        }
        b.confirmation?.let { (label, command) ->
            AlertDialog(
                onDismissRequest = { b.confirmation = null },
                title = { Text(label) },
                confirmButton = {
                    Button(
                        { b.send(command) },
                        enabled = !b.busy,
                        modifier = Modifier.channelFocus(),
                    ) {
                        Text("Confirm")
                    }
                },
                dismissButton = {
                    TextButton({ b.confirmation = null }, modifier = Modifier.channelFocus()) {
                        Text("Back")
                    }
                },
            )
        }
        b.playing?.let { screen ->
            val next =
                if (screen.target.channel != null && (b.guide?.total ?: 0) > 1) b::switch else null
            LivePlayer(
                b.session,
                screen.ticket,
                screen.title,
                next,
                television = television,
                issue = b.error,
                finish = { b.stop(screen) },
                failure = { b.stop(screen, it) },
            )
        }
        BroadcastFeedback(b)
    }
}

/** Keep the guide's composition stable when loading feedback comes and goes.
 * Recreating the lazy rows loses the focused remote control or search field. */
@Composable
private fun BroadcastFeedback(b: Browser) {
    if (b.playing != null || b.confirmation != null) return
    b.error?.let { FerrexFeedback("Live TV", it, onDismiss = { b.error = null }) }
    b.notice?.let { FerrexFeedback(it, kind = FeedbackKind.Toast, onDismiss = { b.notice = null }) }
    if (b.draft == null) {
        b.readError?.let {
            FerrexFeedback(
                "Live TV",
                it,
                FeedbackKind.WarningToast,
                action = FerrexStatusAction("Refresh", enabled = !b.busy) { b.refresh() },
            )
        }
    }
    if (b.busy || b.showLoading) {
        FerrexFeedback(
            if (b.busy) "Updating Live TV…" else "Loading Live TV…",
            kind = FeedbackKind.Progress,
        )
    }
}

@Composable
private fun Unavailable() {
    Text("This selection is no longer available. Refresh the guide.")
}
