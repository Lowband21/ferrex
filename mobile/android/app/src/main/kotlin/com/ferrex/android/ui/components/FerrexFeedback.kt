package com.ferrex.android.ui.components

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalAccessibilityManager
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.Popup
import kotlinx.coroutines.delay

/** An Issue is available from the warning count without announcing it or moving focus. */
internal enum class FeedbackKind { Alert, Toast, WarningToast, Issue, Progress }

internal data class FeedbackKey(
    val title: String,
    val message: String,
    val kind: FeedbackKind,
    val subject: Any?,
)

private class Report(
    val key: FeedbackKey,
    val acknowledged: MutableState<Boolean>,
    val actions: State<List<FerrexStatusAction>>,
    val dismissed: State<(() -> Unit)?>,
    val tag: String?,
    val alignment: Alignment,
) {
    var reviewing by mutableStateOf(false)
        private set

    fun review() {
        reviewing = true
        acknowledged.value = false
    }

    fun dismiss() {
        reviewing = false
        acknowledged.value = true
        dismissed.value?.invoke()
    }

    fun perform(action: FerrexStatusAction) {
        if (action.enabled) {
            reviewing = false
            acknowledged.value = true
            action.onClick()
        }
    }
}

internal fun <T> nextFeedback(items: List<T>, kind: (T) -> FeedbackKind): T? =
    items.firstOrNull { kind(it) == FeedbackKind.Alert }
        ?: items.firstOrNull { kind(it) == FeedbackKind.Toast || kind(it) == FeedbackKind.WarningToast }
        ?: items.firstOrNull { kind(it) == FeedbackKind.Progress }

private fun List<Report>.recoverable() = filter {
    it.key.kind == FeedbackKind.Issue || it.key.kind == FeedbackKind.WarningToast ||
        it.acknowledged.value && it.actions.value.isNotEmpty()
}

private class Inbox {
    val reports = mutableStateListOf<Report>()
    var anchors by mutableIntStateOf(0)
    var choosing by mutableStateOf(false)

    fun open() {
        val available = reports.distinctBy { it.key }.recoverable()
        when (available.size) {
            0 -> Unit
            1 -> available.first().review()
            else -> choosing = true
        }
    }
}

private val LocalInbox = staticCompositionLocalOf<Inbox?> { null }

/** How often this session's server was away and came back. */
internal val LocalRestorations = compositionLocalOf { 0L }

/**
 * Reads again as soon as the server is back: a read that an outage cut short would otherwise leave
 * its warning until someone pressed Retry. Compose it always and let [read] see whether something is
 * missing, because a page puts such a warning and its Retry away while the connection is down.
 */
@Composable
internal fun RereadAfterOutage(read: () -> Unit) {
    val restorations = LocalRestorations.current
    val current = rememberUpdatedState(read)
    val seen = remember { longArrayOf(restorations) }
    LaunchedEffect(restorations) {
        if (seen[0] != restorations) {
            seen[0] = restorations
            current.value()
        }
    }
}

/** A shell with its own remote navigation can keep review in that focus order. */
@Composable
internal fun FerrexIssueAccess(content: @Composable (Int, () -> Unit) -> Unit) {
    val inbox = LocalInbox.current ?: return
    DisposableEffect(inbox) {
        inbox.anchors++
        onDispose { inbox.anchors-- }
    }
    content(inbox.reports.distinctBy { it.key }.recoverable().size, inbox::open)
}

/**
 * Publish from the owning screen outside lazy items. No layout node is added.
 * Changing callbacks does not restart a toast. Clearing the cause or leaving
 * the route removes even a queued report and its actions.
 */
@Composable
internal fun FerrexFeedback(
    title: String,
    message: String = "",
    kind: FeedbackKind = FeedbackKind.Alert,
    subject: Any? = null,
    action: FerrexStatusAction? = null,
    actions: List<FerrexStatusAction> = listOfNotNull(action),
    testTag: String? = null,
    toastAlignment: Alignment = Alignment.BottomCenter,
    onDismiss: (() -> Unit)? = null,
) {
    if (title.isBlank() && message.isBlank()) return
    val inbox = LocalInbox.current
    val key = FeedbackKey(title, message, kind, subject)
    val acknowledged = rememberSaveable(key) { mutableStateOf(false) }
    val currentActions = rememberUpdatedState(actions)
    val currentDismiss = rememberUpdatedState(onDismiss)
    val report = remember(key, testTag, toastAlignment) {
        Report(key, acknowledged, currentActions, currentDismiss, testTag, toastAlignment)
    }
    RereadAfterOutage { currentActions.value.firstOrNull { it.rereads && it.enabled }?.onClick?.invoke() }
    if (inbox == null) {
        // Standalone components in previews have no app window host.
        Popup(alignment = toastAlignment) {
            val preview = remember(report) { Inbox().apply { reports.add(report) } }
            Box { FeedbackOverlay(preview, tv = false) }
        }
    } else {
        DisposableEffect(inbox, report) {
            inbox.reports.add(report)
            onDispose {
                inbox.reports.remove(report)
                if (inbox.reports.isEmpty()) inbox.choosing = false
            }
        }
    }
}

@Composable
internal fun FerrexFeedbackHost(tv: Boolean = false, content: @Composable () -> Unit) {
    val inbox = remember { Inbox() }
    CompositionLocalProvider(LocalInbox provides inbox) {
        Box(propagateMinConstraints = true) {
            content()
            if (inbox.reports.isNotEmpty()) {
                Box(Modifier.matchParentSize().safeDrawingPadding()) {
                    FeedbackOverlay(inbox, tv)
                }
            }
        }
    }
}

@Composable
private fun BoxScope.FeedbackOverlay(inbox: Inbox, tv: Boolean) {
    val unique = inbox.reports.distinctBy { it.key }
    val recoverable = unique.recoverable()
    val pending = unique.filterNot { it.acknowledged.value }
    val current = pending.firstOrNull { it.reviewing } ?: nextFeedback(pending) { it.key.kind }
    if (inbox.choosing) {
        if (recoverable.isEmpty()) {
            SideEffect { inbox.choosing = false }
        } else {
            IssueChooser(inbox, recoverable, tv)
            return
        }
    }
    if (current != null) {
        key(current) {
            when {
                current.reviewing || current.key.kind == FeedbackKind.Alert -> FeedbackDialog(current, tv)
                current.key.kind == FeedbackKind.Progress -> Surface(
                    modifier = Modifier.align(Alignment.TopCenter).padding(12.dp),
                    shape = MaterialTheme.shapes.medium, tonalElevation = 6.dp,
                ) {
                    Row(Modifier.padding(12.dp), verticalAlignment = Alignment.CenterVertically) {
                        CircularProgressIndicator(Modifier.size(20.dp))
                        Text(current.key.title, Modifier.padding(start = 10.dp))
                    }
                }
                else -> FerrexToast(current, Modifier.align(current.alignment))
            }
        }
        return
    }
    if (recoverable.isEmpty() || inbox.anchors > 0) return
    // Returning an issue to the queue never runs the underlying operation.
    FilledTonalButton(
        onClick = inbox::open,
        modifier = Modifier.align(if (recoverable.first().alignment == Alignment.TopCenter) Alignment.TopEnd else Alignment.BottomEnd)
            .padding(12.dp).semantics {
                contentDescription = "Review " + recoverable.size + " issues. " + recoverable.joinToString { it.key.title }
            }
            .testTag("feedback.review"),
    ) {
        BrowseIcon("warning", tint = LocalContentColor.current)
        Text(recoverable.size.toString(), Modifier.padding(start = 6.dp))
    }
}

@Composable
private fun IssueChooser(inbox: Inbox, recoverable: List<Report>, tv: Boolean) {
    val cancel = remember { FocusRequester() }
    AlertDialog(
        onDismissRequest = { inbox.choosing = false },
        title = { Text("Review issues") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                recoverable.forEach { item ->
                    TextButton(onClick = { inbox.choosing = false; item.review() }, modifier = Modifier.remoteFocusRing(tv)) {
                        Column {
                            Text(item.key.title)
                            if (item.key.message.isNotBlank()) Text(item.key.message, style = MaterialTheme.typography.bodySmall)
                        }
                    }
                }
            }
        },
        confirmButton = {
            RemoteDialogFocus(tv, cancel)
            TextButton(onClick = { inbox.choosing = false }, modifier = Modifier.focusRequester(cancel).remoteFocusRing(tv)) {
                Text("Dismiss")
            }
        },
    )
}

@Composable
private fun FeedbackDialog(report: Report, tv: Boolean) {
    val cancel = remember { FocusRequester() }
    Dialog(onDismissRequest = report::dismiss) {
        Surface(
            modifier = Modifier.widthIn(max = 480.dp).fillMaxWidth().testTag(report.tag ?: "feedback.alert")
                .semantics { paneTitle = report.key.title },
            shape = MaterialTheme.shapes.extraLarge, tonalElevation = 8.dp,
        ) {
            Column(Modifier.verticalScroll(rememberScrollState()).padding(22.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(report.key.title, style = MaterialTheme.typography.titleLarge, modifier = Modifier.semantics { heading() })
                if (report.key.message.isNotBlank()) Text(report.key.message, style = MaterialTheme.typography.bodyLarge)
                for ((index, action) in report.actions.value.withIndex()) {
                    Button(onClick = { report.perform(action) }, enabled = action.enabled,
                        modifier = Modifier.fillMaxWidth().remoteFocusRing(tv).testTag("feedback.action.$index"),
                        colors = ButtonDefaults.buttonColors(containerColor = if (action.role == FerrexActionRole.DestructiveReset)
                            MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary)) {
                        Column(horizontalAlignment = Alignment.CenterHorizontally) {
                            Text(action.label)
                            action.subtitle?.let { Text(it, style = MaterialTheme.typography.bodySmall) }
                        }
                    }
                }
                OutlinedButton(onClick = report::dismiss, modifier = Modifier.fillMaxWidth().focusRequester(cancel).remoteFocusRing(tv).testTag("feedback.dismiss")) {
                    Text("Dismiss")
                }
            }
        }
        // A remote's next Select cannot accidentally repeat a write.
        RemoteDialogFocus(tv, cancel)
    }
}

@Composable
private fun FerrexToast(report: Report, modifier: Modifier) {
    val warning = report.key.kind == FeedbackKind.WarningToast
    val buttons = report.actions.value
    val accessibility = LocalAccessibilityManager.current
    val timeout = if (warning || buttons.isNotEmpty()) 8_000L else 4_000L
    LaunchedEffect(report, accessibility) {
        delay(accessibility?.calculateRecommendedTimeoutMillis(timeout, containsText = true, containsControls = true) ?: timeout)
        if (report.actions.value.isEmpty() || report.dismissed.value != null) report.dismiss() else report.acknowledged.value = true
    }
    val scheme = MaterialTheme.colorScheme
    Surface(
        modifier = modifier.padding(14.dp).widthIn(max = 520.dp).heightIn(max = 240.dp).fillMaxWidth()
            .testTag(report.tag ?: "feedback.toast").semantics { liveRegion = LiveRegionMode.Polite },
        color = scheme.surface, shape = MaterialTheme.shapes.medium, shadowElevation = 8.dp, tonalElevation = 6.dp,
    ) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 8.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(report.key.title, style = MaterialTheme.typography.titleMedium,
                        color = if (warning) scheme.error else scheme.onSurface)
                    if (report.key.message.isNotBlank()) Text(report.key.message, style = MaterialTheme.typography.bodyMedium)
                }
                TextButton(onClick = report::dismiss, modifier = Modifier.testTag("feedback.dismiss")) { Text("Dismiss") }
            }
            buttons.forEachIndexed { index, action ->
                TextButton(onClick = { report.perform(action) }, enabled = action.enabled, modifier = Modifier.testTag("feedback.action.$index")) { Text(action.label) }
            }
        }
    }
}

/** Keep space for validation through every edit, including a cleared error. */
@Composable
internal fun FerrexFieldGuidance(message: String?, modifier: Modifier = Modifier) {
    Text(
        message.orEmpty(),
        modifier = modifier.fillMaxWidth().height(with(LocalDensity.current) { 44.sp.toDp() })
            .verticalScroll(rememberScrollState()).semantics { liveRegion = LiveRegionMode.Polite },
        color = MaterialTheme.colorScheme.error,
        style = MaterialTheme.typography.bodySmall,
    )
}
