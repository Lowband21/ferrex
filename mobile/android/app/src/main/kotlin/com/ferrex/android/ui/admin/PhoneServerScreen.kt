package com.ferrex.android.ui.admin

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Badge
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import com.ferrex.android.core.admin.AdminIdentity
import com.ferrex.android.core.admin.AdminPermissions
import com.ferrex.android.core.admin.AdminRights
import com.ferrex.android.core.admin.AdminTransport
import com.ferrex.android.core.admin.ScanOrder
import com.ferrex.android.core.admin.ServerFailure
import com.ferrex.android.core.admin.ServerLibrary
import com.ferrex.android.core.admin.ServerNeed
import com.ferrex.android.core.admin.ServerPart
import com.ferrex.android.core.admin.ServerRemedy
import com.ferrex.android.core.admin.ServerScan
import com.ferrex.android.core.admin.ServerViewer
import com.ferrex.android.core.admin.ServerWatch
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.mediaart.MediaArtObject
import com.ferrex.android.core.mediaart.MediaArtRequest
import com.ferrex.android.ui.artwork.LocalArtworkUi
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.components.FerrexMediaArt
import com.ferrex.android.ui.theme.FerrexDesignTokens
import com.ferrex.android.ui.theme.ModernBrowseTheme
import kotlinx.coroutines.delay

/** What needs somebody is amber, always together with a sign or a number. */
private val Calls: Color get() = FerrexDesignTokens.Palette.Warning

/** Stops what somebody watches, has the server look again, and tries failed work again. */
private const val RUN_JOBS = "server:manage_tasks"

/** What this account may not see is not waited for either. The server decides that, [rights] only tell it sooner. */
private fun ServerPart<*>.isFor(rights: AdminPermissions, needed: List<String>) =
    denied == null && (known != null || rights.hasAny(needed))

/** One for each sign-in: the Server screen and the signs that lead there get the same. */
@Composable
internal fun rememberServerWatch(session: SignedInSession, transport: AdminTransport): ServerWatch {
    val identity = remember(session.serverUrl, session.user.id, session.sessionKey) {
        AdminIdentity(session.serverUrl, session.user.id, session.sessionKey)
    }
    return viewModel(key = serverWatchKey(identity), factory = viewModelFactory { initializer { ServerWatch(transport, identity) } })
}

internal fun serverWatchKey(identity: AdminIdentity) = "server:${identity.origin}:${identity.userId}:${identity.sessionKey}"

/** Runs while the app is in front, and from the start each time it comes back or [again] changes. */
@Composable
private fun WhileInFront(watch: ServerWatch, again: Any?, run: suspend () -> Unit) {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(watch, lifecycle, again) { lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) { run() } }
}

/** Keeps the count for the signs while the app is in front. */
@Composable
internal fun ServerGlance(watch: ServerWatch, online: Boolean) {
    WhileInFront(watch, online) { if (online) watch.glance() }
}

/**
 * How many things need somebody. It is on every step of the way to the Server screen, and [said]
 * unless the words beside it say the same.
 */
@Composable
internal fun ServerSign(calls: Int, modifier: Modifier = Modifier, said: Boolean = true) {
    if (calls == 0) return
    // Material makes it 16dp wide. With large text its line is higher than that, and it has to be as
    // wide to stay round. The line keeps its proportion to the letters.
    val style = MaterialTheme.typography.labelSmall
    val line = with(LocalDensity.current) { style.fontSize.toDp() } * (style.lineHeight.value / style.fontSize.value)
    Badge(modifier.defaultMinSize(minWidth = line.coerceAtLeast(16.dp)).clearAndSetSemantics {
        if (said) contentDescription = "${needsYou(calls)} on the server"
    }, containerColor = Calls, contentColor = ModernBrowseTheme.Canvas) { Text("$calls") }
}

/** The same on an icon of the header, which does not grow with the text size. */
@Composable
internal fun ServerIconSign(calls: Int, modifier: Modifier = Modifier) =
    CompositionLocalProvider(LocalDensity provides Density(LocalDensity.current.density)) { ServerSign(calls, modifier) }

/** Opens a page of the console in the browser. */
@Composable
internal fun rememberConsoleOpener(watch: ServerWatch): (page: String?) -> Unit {
    val browser = LocalUriHandler.current
    return remember(browser, watch) {
        { page ->
            val address = watch.console(page)
            if (address != null && runCatching { browser.openUri(address) }.isFailure) {
                watch.tell("No app on this device opens web pages.")
            }
        }
    }
}

/** What the Server screen has around its list: it asks while it is open, can be pulled, and answers. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ServerFrame(watch: ServerWatch?, content: @Composable () -> Unit) {
    if (watch == null) { content(); return }
    WhileInFront(watch, null) { watch.follow() }
    watch.notice?.let { notice ->
        FerrexFeedback(notice.text, kind = if (notice.wrong) FeedbackKind.Alert else FeedbackKind.Toast,
            subject = notice, onDismiss = { watch.heard(notice) })
    }
    PullToRefreshBox(watch.refreshing, watch::refresh, Modifier.fillMaxSize().testTag("server.pull")) {
        content()
    }
    watch.question?.let { viewer ->
        AlertDialog(
            onDismissRequest = watch::no,
            title = { Text(viewer.stopQuestion()) },
            text = { Text(viewer.stopConsequence(), Modifier.verticalScroll(rememberScrollState())) },
            confirmButton = {
                TextButton(watch::yes, Modifier.testTag("server.stop.yes"),
                    colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error)) { Text("Stop") }
            },
            dismissButton = { TextButton(watch::no) { Text("Cancel") } },
        )
    }
}

/** What time it is, to the minute, while the screen is open. */
@Composable
internal fun rememberServerClock(watch: ServerWatch): ServerClock {
    var now by remember(watch) { mutableLongStateOf(watch.now()) }
    WhileInFront(watch, null) {
        while (true) {
            now = watch.now()
            delay(60_000 - now % 60_000)
        }
    }
    return remember(now) { ServerClock(now) }
}

/**
 * How the server is, who is watching, and what it does. A part that this account may not see is
 * left out, and [rights] tell which buttons it gets. [roomy] tells whether pictures fit beside the
 * words.
 */
internal fun LazyListScope.serverItems(watch: ServerWatch, clock: ServerClock, rights: AdminPermissions, roomy: Boolean,
    open: (page: String?) -> Unit) {
    val refused = listOf(watch.health, watch.playback, watch.libraries, watch.jobs).map { it.denied }
    if (null !in refused) item("server:denied") {
        Words(refused.firstNotNullOfOrNull { it?.ifBlank { null } } ?: "Your account may not do this")
    }
    val address = watch.console()
    healthItems(watch, clock, rights, address != null && !watch.hasNoConsole, open)
    viewerItems(watch, rights, roomy)
    workItems(watch, clock, rights)
    // On a direct connection the health answer tells where a browser can go. Until then nobody knows.
    val health = watch.health
    if (address == null && health.known == null && !health.over && rights.hasAny(AdminRights.WORK)) return
    item("server:console") {
        val more = if (rights.admin) "Settings, backups, people and logs are" else "What else this account may do is"
        Column(Modifier.padding(top = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (address == null) {
                Quiet("$more in the server's console. ${rights.noWebAddress()}")
            } else if (watch.hasNoConsole) {
                Quiet(noConsole(address))
            } else {
                Button({ open(null) }, Modifier.fillMaxWidth().testTag("server.console")) { Text("Open the whole console") }
                Quiet("$more there. It opens in the browser at $address")
            }
        }
    }
}

private fun LazyListScope.healthItems(watch: ServerWatch, clock: ServerClock, rights: AdminPermissions, canOpen: Boolean,
    open: (String?) -> Unit) {
    val health = watch.health
    item("server:health") {
        val known = health.known
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Column(Modifier.weight(1f)) {
                if (!health.isFor(rights, AdminRights.WORK)) {
                    Text("Server issues", style = MaterialTheme.typography.titleMedium)
                } else if (known == null) {
                    Part("How it is") { Status(health.why()) }
                } else {
                    Part(known.summary(), Modifier.testTag("server.summary")) { Quiet(known.about(clock)) }
                }
            }
            ServerIssues(watch, clock, rights, canOpen, open)
        }
    }
}

/** Polling can change the count. Only opening the list shows its remedies. */
@Composable
private fun ServerIssues(watch: ServerWatch, clock: ServerClock, rights: AdminPermissions,
    canOpen: Boolean, open: (String?) -> Unit) {
    var showing by remember(watch) { mutableStateOf(false) }
    val needs = if (watch.health.denied == null) watch.health.known?.needs.orEmpty() else emptyList()
    val loss = watch.loss
    val warnings = if (loss != null) listOf(loss.said(clock)) else
        listOf(watch.health, watch.playback, watch.libraries, watch.jobs)
            .mapNotNull { if (it.known != null && it.denied == null) it.why() else null }.distinct()
    val count = needs.size + warnings.size
    val tint = if (count == 0) MaterialTheme.colorScheme.onSurfaceVariant else Calls
    TextButton(onClick = { showing = true }, modifier = Modifier.testTag("server.issues")
        .semantics { contentDescription = "Server issues ($count)" }) {
        BrowseIcon("warning", tint = tint)
        Text(count.toString(), Modifier.padding(start = 6.dp), color = tint)
    }
    if (showing) {
        AlertDialog(
            onDismissRequest = { showing = false },
            title = { Text("Server issues") },
            text = {
                Column(Modifier.testTag("server.issues.list").verticalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(14.dp)) {
                    if (count == 0) Text("No current issues.")
                    warnings.forEach { Text(it) }
                    if (warnings.isNotEmpty()) {
                        OutlinedButton({ showing = false; watch.refresh() }, enabled = !watch.refreshing) { Text("Refresh") }
                    }
                    needs.forEach { need ->
                        NeedItem(need, clock, watch, rights, canOpen, open) { showing = false }
                    }
                }
            },
            confirmButton = {
                TextButton({ showing = false }, Modifier.testTag("server.issues.close")) { Text("Close") }
            },
        )
    }
}

@Composable
private fun NeedItem(need: ServerNeed, clock: ServerClock, watch: ServerWatch, rights: AdminPermissions, canOpen: Boolean,
    open: (String?) -> Unit, close: () -> Unit) {
    Band(if (need.calls) Calls else MaterialTheme.colorScheme.onSurfaceVariant, if (need.calls) "warning" else "status") {
        Together {
            Text(need.title, style = MaterialTheme.typography.titleMedium)
            Quiet(need.said(clock))
        }
        when (val remedy = need.remedy?.let { ServerRemedy.of(it) }) {
            ServerRemedy.LookAgain -> if (rights.has(RUN_JOBS)) OutlinedButton({ close(); watch.lookAgain(need) }, enabled = !watch.isLooking()) {
                Text(if (watch.isLooking()) "Checking…" else "Check again")
            }
            is ServerRemedy.Console -> if (canOpen && rights.hasAny(remedy.rights)) OutlinedButton({ close(); open(remedy.page) }) { Text(remedy.word) }
            null -> Unit
        }
    }
}

private fun LazyListScope.viewerItems(watch: ServerWatch, rights: AdminPermissions, roomy: Boolean) {
    val playback = watch.playback
    if (!playback.isFor(rights, AdminRights.VIEWERS)) return
    item("server:watching") {
        Part("Watching now") {
            playback.known?.let { Quiet(it.summary()) }
            if (playback.known == null) Status(playback.why())
        }
    }
    val viewers = playback.known?.watching.orEmpty()
    // Without a single picture, as from an older server, the room for them is better used for words.
    val pictures = roomy && viewers.any { it.backdrop != null }
    items(viewers.named { (it.key ?: listOf(it.user, it.device, it.title)).toString() }, { "server:viewer:${it.first}" }) { (_, viewer) ->
        ViewerItem(viewer, watch, rights, pictures)
    }
}

@Composable
private fun ViewerItem(viewer: ServerViewer, watch: ServerWatch, rights: AdminPermissions, pictures: Boolean) {
    Row(Modifier.fillMaxWidth().testTag("server.viewer"), Arrangement.spacedBy(14.dp)) {
        if (pictures) Backdrop(viewer.backdrop, Modifier.width(112.dp))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Together {
                Text(viewer.title, style = MaterialTheme.typography.titleMedium)
                Quiet(viewer.who())
                Text(viewer.plays, style = MaterialTheme.typography.bodyMedium,
                    color = if (viewer.converted) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant)
                viewer.why?.takeIf { it.isNotBlank() }?.let { Quiet(it) }
                viewer.share()?.let { Progress(it) }
                viewer.place()?.let { Quiet(it) }
            }
            if (viewer.key != null && rights.has(RUN_JOBS)) {
                val stopping = watch.isStopping(viewer)
                val about = "${if (stopping) "Stopping" else "Stop"} ${viewer.title} for ${viewer.user}"
                StopButton(if (stopping) "Stopping…" else "Stop", !stopping, about) { watch.ask(viewer) }
            }
        }
    }
}

private fun LazyListScope.workItems(watch: ServerWatch, clock: ServerClock, rights: AdminPermissions) {
    val (libraries, jobs) = watch.libraries to watch.jobs
    val parts = listOfNotNull(libraries.takeIf { it.isFor(rights, AdminRights.LIBRARIES) }, jobs.takeIf { it.isFor(rights, AdminRights.WORK) })
    if (parts.isEmpty()) return
    val scans = libraries.known?.all.orEmpty().mapNotNull { library -> library.scan?.let { library to it } }
    val others = jobs.known?.others(scans = libraries.known != null).orEmpty()
    val tasks = jobs.known?.regular.orEmpty().filter { it.running }
    item("server:work") {
        Part("Scans and jobs") {
            // An older server has neither, and it is enough to say so once.
            val why = parts.filter { it.known == null }.mapNotNull { it.why() }.distinct()
            why.forEach { Status(it) }
            if (why.isEmpty() && parts.any { it.known == null }) Status(null)
            if (parts.all { it.known != null } && scans.isEmpty() && others.isEmpty() && tasks.isEmpty()) Quiet("Nothing to do")
        }
    }
    items(scans.named { it.first.id }, { "server:scan:${it.first}" }) { (_, one) -> ScanItem(one.first, one.second, watch, rights) }
    items(others.named { it.kind }, { "server:job:${it.first}" }) { (_, work) -> Line(work.title, work.numbers()) }
    items(tasks.named { it.task }, { "server:task:${it.first}" }) { (_, task) -> Line(task.title, "Running now") }
    jobs.known?.failures()?.let { failures ->
        item("server:failures") {
            Text(failures, Modifier.padding(top = 6.dp).semantics { heading() }, style = MaterialTheme.typography.titleMedium)
        }
        items(jobs.known?.failed.orEmpty().named { it.which.toString() }, { "server:failure:${it.first}" }) { (_, failure) ->
            FailureItem(failure, clock, watch, rights)
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ScanItem(library: ServerLibrary, scan: ServerScan, watch: ServerWatch, rights: AdminPermissions) {
    Column(Modifier.fillMaxWidth().testTag("server.scan"), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Together {
            Text(library.name, style = MaterialTheme.typography.titleMedium)
            Quiet(scan.status())
            scan.share()?.let { Progress(it) }
            library.looksAt()?.let { Quiet(it) }
        }
        val ordered = watch.isOrdered(library)
        if (rights.has("libraries:scan")) FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            for (order in scan.orders()) {
                val about = order.about(library)
                if (order == ScanOrder.Stop) StopButton(order.word, !ordered, about) { watch.order(library, order) }
                else OutlinedButton({ watch.order(library, order) }, Modifier.semantics { contentDescription = about }, !ordered) {
                    Text(order.word)
                }
            }
            if (ordered) Waiting(Modifier.align(Alignment.CenterVertically))
        }
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = .35f))
    }
}

@Composable
private fun FailureItem(failure: ServerFailure, clock: ServerClock, watch: ServerWatch, rights: AdminPermissions) {
    Band(Calls, "warning") {
        Together {
            Text(failure.reason(), style = MaterialTheme.typography.titleMedium)
            Quiet(failure.about(clock))
        }
        val trying = watch.isTrying(failure)
        if (rights.has(RUN_JOBS)) OutlinedButton({ watch.tryAgain(failure) }, enabled = !trying) { Text(if (trying) "Trying again…" else "Try again") }
    }
}

/** A heading, and below it what is to be said about the whole part. */
@Composable
private fun Part(title: String, modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxWidth().padding(top = 10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(title, modifier.semantics { heading() }, style = MaterialTheme.typography.titleLarge,
            color = MaterialTheme.colorScheme.primary)
        content()
    }
}

/** Something that stands out, with a sign beside it because a colour alone says nothing to some. */
@Composable
private fun Band(ink: Color, sign: String, modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Surface(modifier.fillMaxWidth(), color = ink.copy(alpha = .1f), contentColor = MaterialTheme.colorScheme.onSurface) {
        Row(Modifier.padding(12.dp), Arrangement.spacedBy(12.dp)) {
            // It grows with the text, so that it stays beside the first line.
            BrowseIcon(sign, size = with(LocalDensity.current) { 22.sp.toDp() }, tint = ink)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(8.dp), content = content)
        }
    }
}

/** Lines that a screen reader reads in one go. */
@Composable
private fun Together(content: @Composable ColumnScope.() -> Unit) =
    Column(Modifier.semantics(mergeDescendants = true) {}, verticalArrangement = Arrangement.spacedBy(4.dp), content = content)

/** One line, or two if the text is large. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Line(title: String, words: String) {
    FlowRow(Modifier.fillMaxWidth().semantics(mergeDescendants = true) {}, Arrangement.SpaceBetween) {
        Text(title, Modifier.alignByBaseline(), style = MaterialTheme.typography.bodyLarge)
        Quiet(words, Modifier.alignByBaseline())
    }
}

/** Why there is nothing to show, or that an answer is on its way. */
@Composable
private fun Status(why: String?) {
    if (why != null) Quiet(why)
    else Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Waiting()
        Quiet("Asking the server")
    }
}

@Composable
private fun Waiting(modifier: Modifier = Modifier) = CircularProgressIndicator(modifier.size(18.dp), strokeWidth = 2.dp)

@Composable
private fun Words(text: String) = Text(text, style = MaterialTheme.typography.bodyMedium)

@Composable
private fun Quiet(text: String, modifier: Modifier = Modifier) =
    Text(text, modifier, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)

/** The words beside it say the same. */
@Composable
private fun Progress(share: Float) =
    LinearProgressIndicator({ share }, Modifier.fillMaxWidth().padding(vertical = 4.dp).clearAndSetSemantics {}, color = ModernBrowseTheme.Progress)

/** [about] says what stops, since there can be many of these buttons. */
@Composable
private fun StopButton(label: String, enabled: Boolean, about: String, stop: () -> Unit) =
    OutlinedButton(stop, Modifier.semantics { contentDescription = about }, enabled,
        colors = ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.error)) { Text(label) }

/** The image behind a title, or its place. It is loaded with those that the app shows elsewhere. */
@Composable
private fun Backdrop(id: String?, modifier: Modifier) {
    val artwork = LocalArtworkUi.current ?: return
    val loader = artwork.loader ?: return
    val key = remember(id) { id?.let { ImageRequestKey(it, BrowseImageCategory.Backdrop, BackdropImageSize.W300) } }
    DisposableEffect(artwork.demand, key) {
        val demand = artwork.demand
        if (key != null) demand[key] = (demand[key] ?: 0) + 1
        onDispose {
            if (key != null) {
                val left = (demand[key] ?: 1) - 1
                if (left > 0) demand[key] = left else demand.remove(key)
            }
        }
    }
    FerrexMediaArt(MediaArtObject.forCategory(BrowseImageCategory.Backdrop, key?.let { MediaArtRequest(it) }),
        key?.let { artwork.resolutions[it] }, loader, contentDescription = null, modifier = modifier, showPlaceholderText = false)
}

/** With names that stay the same from answer to answer and never appear twice, as lists need them. */
private fun <T> List<T>.named(name: (T) -> String): List<Pair<String, T>> {
    val seen = mutableMapOf<String, Int>()
    return map { one ->
        val times = seen.merge(name(one), 1, Int::plus)
        "${name(one)}#$times" to one
    }
}
