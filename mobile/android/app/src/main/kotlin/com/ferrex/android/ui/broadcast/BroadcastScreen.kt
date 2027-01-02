@file:OptIn(
    androidx.compose.foundation.ExperimentalFoundationApi::class,
    androidx.compose.foundation.layout.ExperimentalLayoutApi::class,
)

package com.ferrex.android.ui.broadcast

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import com.ferrex.android.core.broadcast.*
import com.ferrex.android.core.channels.ChannelBinding
import com.ferrex.android.ui.channels.ChannelKeepButton
import com.ferrex.android.ui.channels.channelFocus
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FerrexStatusAction
import com.ferrex.android.ui.components.LocalRestorations
import com.ferrex.android.ui.components.remoteFocusRing
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import kotlinx.serialization.json.*

internal fun otherOccurrence(at: Long, zone: ZoneId): Long? {
    val wall = Instant.ofEpochSecond(at).atZone(zone).toLocalDateTime()
    return zone.rules.getValidOffsets(wall).map { wall.toEpochSecond(it) }.firstOrNull { it != at }
}

internal fun clock(
    at: Long,
    pattern: String = "EEE d MMM  HH:mm",
    zone: ZoneId = ZoneId.systemDefault(),
): String {
    val repeated = "HH:mm" in pattern && otherOccurrence(at, zone) != null
    val format = if (repeated) pattern + " xxx" else pattern
    return Instant.ofEpochSecond(at).atZone(zone).format(DateTimeFormatter.ofPattern(format))
}

internal fun endTime(start: Long, end: Long, estimated: Boolean): String {
    val label = if (localDay(start) == localDay(end)) clock(end, "HH:mm") else clock(end)
    return if (estimated) label + " (estimated)" else label
}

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

/**
 * Save the viewer's place across rotation. Grants are private to a single binding and are always
 * rechecked before a restored tab can open.
 */
internal class BroadcastDirectory(private val requested: MutableState<BroadcastTab?>) {
    var access by mutableStateOf(BroadcastAccess.Hidden)
        private set

    val tab: BroadcastTab?
        get() = requested.value?.takeIf { it in access.tabs }

    fun update(value: BroadcastAccess) {
        access = value
        requested.value = tab
    }

    fun select(tab: BroadcastTab?) {
        requested.value = tab?.takeIf { it in access.tabs }
    }
}

@Composable
internal fun rememberBroadcastDirectory(
    transport: BroadcastTransport?,
    binding: ChannelBinding?,
    visible: Boolean,
): BroadcastDirectory {
    val requested = key(binding) { rememberSaveable { mutableStateOf<BroadcastTab?>(null) } }
    val directory = remember(transport, binding) { BroadcastDirectory(requested) }
    if (visible && transport != null && binding != null && directory.tab == null) {
        val lifecycle = LocalLifecycleOwner.current.lifecycle
        // A server that restarts cannot tell who may watch. It is asked again once it is back.
        LaunchedEffect(directory, lifecycle, LocalRestorations.current) {
            lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
                val access = transport.session(binding).access()
                if (isActive) directory.update(access)
            }
        }
    }
    return directory
}

@Composable
internal fun BroadcastEntry(directory: BroadcastDirectory) {
    if (directory.access == BroadcastAccess.Hidden) return
    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        if (directory.access == BroadcastAccess.Live) {
            FilledTonalButton(
                { directory.select(BroadcastTab.Guide) },
                modifier = Modifier.channelFocus(),
            ) {
                Text("Live TV")
            }
        }
        OutlinedButton(
            { directory.select(BroadcastTab.Library) },
            modifier = Modifier.channelFocus(),
        ) {
            Text("Recordings")
        }
    }
}

@Composable
private fun PhoneNavigation(
    b: Browser,
    tabs: List<BroadcastTab>,
    child: Boolean,
    leave: () -> Unit,
) {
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
        for (page in tabs) {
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
    directory: BroadcastDirectory? = null,
) {
    key(transport, binding) {
        val scope = rememberCoroutineScope()
        val b = remember { Browser(transport.session(binding), scope, tab) }
        val tabs = (b.access ?: directory?.access ?: BroadcastAccess.Live).tabs
        LaunchedEffect(b.access, b.tab) {
            b.access?.let { access ->
                directory?.update(access)
                directory?.select(b.tab)
            }
        }
        DisposableEffect(b) { onDispose { b.attached = false } }
        LaunchedEffect(b) { b.refresh() }
        // Poll quickly only while the server is still filling this lineup.
        // A pending first request says nothing about the guide's readiness.
        val initializing = !b.refreshFailed && b.guide?.initializing == true
        LaunchedEffect(b, initializing) {
            while (isActive) {
                delay(if (initializing) 3_000L else 20_000L)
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
        val editorList = rememberLazyListState()
        val editing = b.draft
        val child = editing != null || b.station != null || b.recording != null
        val state = if (editing != null) editorList else if (child) detail else shelf
        val restore = remember { FocusRequester() }
        val primary = remember { FocusRequester() }
        val card = remember { FocusRequester() }
        val first = remember { FocusRequester() }
        val input = LocalInputModeManager.current
        var focusOnOpen by remember { mutableStateOf(television) }
        LaunchedEffect(b.tab, b.query, b.filter, b.category) {
            b.shelfSelection = null
            if (b.tab != BroadcastTab.Guide || b.guideSelection == null) shelf.scrollToItem(0)
        }
        // Focus the first programme once, even if the lineup arrives after
        // the shell. An operator already navigating the controls keeps focus.
        LaunchedEffect(b.tab, child, b.guide?.channels?.isNotEmpty()) {
            if (!focusOnOpen || child || b.tab != BroadcastTab.Guide) return@LaunchedEffect
            val guide = b.guide ?: return@LaunchedEffect
            val channel = guide.channels.firstOrNull() ?: return@LaunchedEffect
            b.guideSelection =
                GuideSelection(
                    channel.id,
                    channel.programmes.firstOrNull { it.end > guide.now }?.id,
                )
            // The row must have been measured before its remote target exists.
            snapshotFlow { shelf.layoutInfo.visibleItemsInfo.any { it.key == channel.id } }
                .first { it }
            input.requestInputMode(InputMode.Keyboard)
            withFrameNanos {}
            if (focusOnOpen && b.guideSelection?.channel == channel.id) {
                restore.requestFocus()
                focusOnOpen = false
            }
        }
        LaunchedEffect(b.tab, child, b.schedule != null) {
            if (!focusOnOpen || child || b.tab != BroadcastTab.Library) return@LaunchedEffect
            val target = b.schedule?.watchCards()?.firstOrNull()?.lead ?: return@LaunchedEffect
            b.shelfSelection = target.id
            // The row must have been measured before its remote target exists.
            snapshotFlow { shelf.layoutInfo.visibleItemsInfo.any { it.key == target.id } }
                .first { it }
            input.requestInputMode(InputMode.Keyboard)
            withFrameNanos {}
            if (focusOnOpen && b.shelfSelection == target.id) {
                card.requestFocus()
                focusOnOpen = false
            }
        }
        LaunchedEffect(
            b.tab,
            b.station,
            b.airing,
            b.recording,
            b.draft?.request,
            b.playing,
            b.filter,
            b.category,
            b.query,
        ) {
            if (child) state.scrollToItem(0)
            if (television && b.playing == null) {
                input.requestInputMode(InputMode.Keyboard)
                if (focusOnOpen && !child) {
                    // A frame can run before the lazy navigation buttons exist.
                    // Give the remote a starting point while waiting for the guide.
                    snapshotFlow {
                            shelf.layoutInfo.visibleItemsInfo.any { it.key == "navigation" }
                        }
                        .first { it }
                    if (focusOnOpen && b.guideSelection == null && b.shelfSelection == null)
                        first.requestFocus()
                    return@LaunchedEffect
                }
                withFrameNanos {}
                val target =
                    when {
                        child -> primary
                        b.tab == BroadcastTab.Guide && b.guideSelection != null -> restore
                        b.tab == BroadcastTab.Library && b.shelfSelection != null -> card
                        b.tab == BroadcastTab.Rules && b.returnAction != null -> card
                        else -> first
                    }
                if (runCatching { target.requestFocus() }.isFailure)
                    runCatching { first.requestFocus() }
            }
        }
        val selected = b.guide?.channels?.firstOrNull { it.id == b.station }
        val programme = selected?.programmes?.firstOrNull { it.id == b.airing }
        val item = b.schedule?.recordings?.firstOrNull { it.id == b.recording }
        val gap = if (television) 10.dp else 12.dp
        Surface(
            modifier.fillMaxSize().onPreviewKeyEvent {
                focusOnOpen = false
                false
            },
            color = MaterialTheme.colorScheme.background,
        ) {
            BoxWithConstraints(Modifier.fillMaxSize()) {
                val scaled = maxWidth / LocalDensity.current.fontScale.coerceAtLeast(1f)
                val grid = scaled >= 780.dp && b.query.query.isBlank()
                val columns =
                    when {
                        scaled >= 1350.dp -> 4
                        scaled >= 980.dp -> 3
                        scaled >= 584.dp -> 2
                        else -> 1
                    }
                // A lazy list can rebuild before its parent recomposes. Keep the rows and
                // navigation targets on the same snapshot as a new lineup arrives.
                val guide = b.guide
                val cursor = remember(b.query) { GuideCursor() }
                val timeline =
                    remember(grid, guide, cursor) {
                        if (grid && guide != null && guide.channels.isNotEmpty())
                            GuideNavigation(
                                guide,
                                guide.anchor(b.query.start != null),
                                shelf,
                                scope,
                                cursor,
                            ) { channel, at ->
                                b.refresh(
                                    b.query.copy(start = at),
                                    follow = GuideSelection(channel, time = at),
                                )
                            }
                        else null
                    }
                LazyColumn(
                    state = state,
                    modifier = Modifier.fillMaxSize(),
                    contentPadding =
                        PaddingValues(
                            start = if (television) 36.dp else 20.dp,
                            end = if (television) 36.dp else 20.dp,
                            top = if (television) 24.dp else 12.dp,
                            bottom = 100.dp,
                        ),
                    verticalArrangement = Arrangement.spacedBy(gap),
                ) {
                    item("navigation") {
                        if (!television) PhoneNavigation(b, tabs, child, leave)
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
                                    tabs.forEach { t ->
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
                    if (b.readOnly)
                        item("session-access") {
                            Text(
                                "Viewing only · Sign in with full access to make changes.",
                                style = MaterialTheme.typography.bodyMedium,
                            )
                        }
                    when {
                        editing != null -> {
                            item("recording-summary") { EditorHeading(b, editing) }
                            stickyHeader(key = "save") { SaveRow(b, editing, primary) }
                            item { Editor(b, editing, television) }
                        }
                        b.recording != null ->
                            item {
                                if (item != null) RecordingPage(b, item, play, primary)
                                else Unavailable()
                            }
                        b.station != null -> {
                            item {
                                if (selected != null && (b.airing == null || programme != null))
                                    StationPage(b, selected, programme, primary)
                                else Unavailable()
                            }
                            if (selected != null && b.airing == null) {
                                if (selected.programmes.isEmpty())
                                    item {
                                        Text(
                                            if (
                                                !b.readOnly &&
                                                    b.guide?.sources?.any {
                                                        it.id == selected.source && it.can_record
                                                    } == true
                                            )
                                                "No guide information for this time. You can still watch or set a timer."
                                            else
                                                "No guide information for this time. You can still watch this channel."
                                        )
                                    }
                                items(selected.programmes, key = { it.id }) { p ->
                                    AiringCard(
                                        p,
                                        b.planned[p.id],
                                        b.guide?.now ?: 0,
                                        Modifier.fillMaxWidth(),
                                    ) {
                                        b.returnAction = null
                                        b.notice = null
                                        b.review = null
                                        b.airing = p.id
                                    }
                                }
                            }
                        }
                        b.tab == BroadcastTab.Guide -> {
                            item("guide-tools") { GuideTools(b, television) }
                            val g = guide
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
                                if (timeline != null && g.channels.isNotEmpty())
                                    stickyHeader(key = "ruler") {
                                        TimeScale(g, timeline, television)
                                    }
                                itemsIndexed(g.channels, key = { _, ch -> ch.id }) { index, _ ->
                                    GuideRow(b, g, index, timeline, television, restore)
                                }
                                if (g.total > GuideQuery.PAGE || b.query.offset > 0)
                                    item { Pager(b, g) }
                            }
                        }
                        b.tab == BroadcastTab.Library -> {
                            val r = b.schedule
                            if (r != null) recordings(b, r, columns, card, play)
                            else if (!b.showLoading && b.readError == null) item { Unavailable() }
                        }
                        else -> {
                            val rules = b.schedule?.rules.orEmpty()
                            if (rules.isEmpty() && !b.showLoading && b.readError == null)
                                item {
                                    Text(
                                        if (BroadcastTab.Guide in tabs)
                                            "Set a timer or record a series from the guide."
                                        else "No recording rules."
                                    )
                                }
                            items(rules, key = { it.id }) { rule ->
                                Card(
                                    onClick = { b.edit(rule) },
                                    enabled = !b.readOnly,
                                    modifier =
                                        Modifier.fillMaxWidth()
                                            .then(
                                                if (b.returnAction == rule.id)
                                                    Modifier.focusRequester(card)
                                                else Modifier
                                            )
                                            .channelFocus(),
                                ) {
                                    Column(Modifier.padding(16.dp)) {
                                        Text(
                                            rule.title,
                                            style = MaterialTheme.typography.titleMedium,
                                        )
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
        }
        if (b.discarding)
            AlertDialog(
                onDismissRequest = { b.discarding = false },
                title = { Text("Discard changes?") },
                text = { Text("Your changes to this recording haven’t been saved.") },
                confirmButton = {
                    TextButton({ b.dismissDraft() }, modifier = Modifier.channelFocus()) {
                        Text("Discard")
                    }
                },
                dismissButton = {
                    ChannelKeepButton("Keep editing") { b.discarding = false }
                },
            )
        b.confirmation?.let { (label, command) ->
            val choosing = command["op"]?.jsonPrimitive?.content == "record_instead"
            AlertDialog(
                onDismissRequest = { b.confirmation = null },
                title = { Text(if (choosing) "Change this airing?" else label) },
                text =
                    if (choosing) {
                        { Text(label, Modifier.verticalScroll(rememberScrollState())) }
                    } else null,
                confirmButton = {
                    Button(
                        { b.send(command) },
                        enabled = !b.busy,
                        modifier = Modifier.channelFocus(),
                    ) {
                        Text(if (choosing) "Record instead" else "Confirm")
                    }
                },
                dismissButton = {
                    ChannelKeepButton("Back") { b.confirmation = null }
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
                dismissIssue = { b.error = null },
                consumeNotice = { if (b.review == null) b.notice = null },
                tuning = b.tuning,
                busy = b.busy,
                notice = b.notice,
                command = { b.send(it.command()) },
                finish = { b.stop(screen) },
                failure = { b.stop(screen, it) },
            )
        }
        BroadcastFeedback(b)
    }
}

/**
 * Keep the guide's composition stable when loading feedback comes and goes. Recreating the lazy
 * rows loses the focused remote control or search field.
 */
@Composable
private fun BroadcastFeedback(b: Browser) {
    if (b.playing != null || b.confirmation != null || b.discarding) return
    b.error?.let { FerrexFeedback("Live TV", it, onDismiss = { b.error = null }) }
    b.notice?.let { notice ->
        val job = b.review?.let { id -> b.schedule?.recordings?.firstOrNull { it.id == id } }
        if (job == null) {
            FerrexFeedback(notice, kind = FeedbackKind.Toast, onDismiss = { b.notice = null })
        } else {
            FerrexFeedback(
                "Recording needs attention",
                notice,
                FeedbackKind.WarningToast,
                subject = job.id,
                action = FerrexStatusAction("Review") { b.inspect(job) },
            )
        }
    }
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
