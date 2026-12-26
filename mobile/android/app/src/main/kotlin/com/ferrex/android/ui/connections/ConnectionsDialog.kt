package com.ferrex.android.ui.connections

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import coil.ImageLoader
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.mediaart.MediaArtObject
import com.ferrex.android.core.mediaart.MediaArtRequest
import com.ferrex.android.core.search.*
import com.ferrex.android.ui.components.FerrexMediaArt
import com.ferrex.android.ui.components.RemoteDialogFocus
import com.ferrex.android.ui.theme.ModernBrowseTheme as Colors
import com.ferrex.android.ui.theme.ModernBrowseTypography
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/** Only requests survive a trip to Details. Never store results or pending writes across accounts. */
internal class ConnectionEntry(
    val scope: ServerCacheScope,
    val reader: ConnectionReader,
    val frame: ULong,
    val source: JsonObject,
    private val trails: MutableMap<ULong, ConnectionTrail>,
    private val admitted: () -> Boolean,
) {
    var images by mutableStateOf(emptySet<ImageRequestKey>())
    val trail: ConnectionTrail? get() = trails[frame]?.takeIf { it.root == source }
    val visible get() = trail != null
    fun current() = admitted() && ContentAccessAuthority.isCurrent(scope)
    fun open() {
        if (!current()) return
        if (trails.size >= 6 && frame !in trails) trails.keys.minOrNull()?.let { trails.remove(it) }
        trails[frame] = ConnectionTrail(source)
    }
    fun replace(old: ConnectionTrail, next: ConnectionTrail?) {
        if (trails[frame] !== old || !current()) return
        if (next == null) trails.remove(frame) else trails[frame] = next
    }
}

@Composable
internal fun rememberConnections(
    scope: ServerCacheScope,
    session: Any?,
    repository: MediaSearchRepository?,
    frame: ULong,
    route: MediaRouteArgs?,
    collection: String?,
    available: Boolean,
    current: () -> Boolean,
): ConnectionEntry? {
    val trails = remember(scope, session, repository) { mutableStateMapOf<ULong, ConnectionTrail>() }
    val source = remember(route, collection) { connectionOrigin(route, collection) } ?: return null
    if (repository == null || !available || !ContentAccessAuthority.isCurrent(scope)) return null
    if (route != null && route.libraryId?.let { ContentAccessAuthority.permits(scope, it) } != true) return null
    val admitted by rememberUpdatedState(current)
    return remember(scope, session, frame, source, repository) {
        ConnectionEntry(scope, repository.connections, frame, source, trails) { admitted() }
    }
}

@Composable
internal fun ConnectionDialog(
    entry: ConnectionEntry?,
    tv: Boolean,
    images: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?,
    onDetails: (MediaRouteArgs) -> Boolean,
) {
    if (entry == null || !entry.current()) return
    val trail = entry.trail ?: return
    val back = { entry.replace(trail, trail.back()) }
    Dialog(onDismissRequest = back, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        ModernBrowseTypography {
            Surface(
                color = Colors.Canvas, contentColor = Colors.Text, shape = RoundedCornerShape(16.dp),
                modifier = Modifier.windowInsetsPadding(WindowInsets.safeDrawing).imePadding()
                    .padding(if (tv) 24.dp else 8.dp).widthIn(max = 820.dp).fillMaxSize().testTag("connections")
                    .semantics { paneTitle = "Connections" },
            ) {
                val first = remember { FocusRequester() }
                Column(Modifier.padding(horizontal = 16.dp, vertical = 10.dp)) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Choice("Back", Modifier.focusRequester(first), press = back)
                        Text("Connections", Modifier.weight(1f).padding(horizontal = 10.dp),
                            color = Colors.Teal, style = MaterialTheme.typography.titleMedium)
                        Choice("Close") { entry.replace(trail, null) }
                    }
                    HorizontalDivider(color = Colors.Muted.copy(alpha = .25f))
                    key(entry, trail.current.request, trail.steps.size) {
                        ConnectionResults(entry, trail, images, loader, onDetails, tv, first)
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ConnectionResults(
    entry: ConnectionEntry,
    trail: ConnectionTrail,
    images: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?,
    onDetails: (MediaRouteArgs) -> Boolean,
    tv: Boolean,
    first: FocusRequester,
) {
    val jobs = rememberCoroutineScope()
    var page by remember { mutableStateOf<ConnectionPage?>(null) }
    var busy by remember { mutableStateOf(true) }
    var error by remember { mutableStateOf<String?>(null) }
    val scroll = rememberScrollState()
    val returnTarget = remember { FocusRequester() }
    var restore by remember { mutableStateOf(trail.current.scroll) }
    val request = trail.current.request
    var query by remember { mutableStateOf((request["text"] as? JsonPrimitive)?.content.orEmpty()) }
    fun active() = entry.current() && entry.trail?.current?.request == request
    suspend fun refresh() {
        if (!active()) return
        val response = entry.reader.page(entry.scope, request)
        if (!active()) return
        page = response
        error = if (response == null) "Check your connection and library access, then refresh. This feature needs a server with Connections." else null
        busy = false
    }
    fun read(next: JsonObject) {
        if (busy || !active()) return
        if (next == request) {
            busy = true
            jobs.launch { refresh() }
        } else entry.replace(trail, trail.advance(next, scroll.value))
    }
    fun change(update: ConnectionInterest) {
        if (busy || !active()) return
        restore = scroll.value
        busy = true
        jobs.launch {
            val confirmed = entry.reader.change(entry.scope, update)
            if (!active()) return@launch
            if (confirmed) refresh() else {
                page = null
                error = "The change couldn’t be confirmed. Refresh to check which reasons you follow."
                busy = false
            }
        }
    }
    LaunchedEffect(Unit) { refresh() }
    LaunchedEffect(busy) {
        // Loading has no scroll range. Wait for the new cards before restoring the selected title.
        if (!busy && page != null) {
            withFrameNanos { }
            scroll.scrollTo(restore)
        }
    }
    val selected = trail.current.selection
    val hasTarget = !busy && selected != null && page?.groups?.any { group ->
        group.items.any { it.open?.id == selected }
    } == true
    // Compose dialogs have their own input mode, even on an already focused TV.
    RemoteDialogFocus(tv, if (hasTarget) returnTarget else first)
    DisposableEffect(entry, page) {
        entry.images = page?.groups.orEmpty().flatMap { it.items }.mapNotNull { it.open?.art() }.take(64).toSet()
        onDispose { entry.images = emptySet() }
    }
    Column(
        Modifier.fillMaxSize().verticalScroll(scroll).padding(vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (busy) {
            Text("Checking your library…", Modifier.semantics { liveRegion = LiveRegionMode.Polite })
            LinearProgressIndicator(Modifier.fillMaxWidth(), color = Colors.Teal)
            return@Column
        }
        error?.let {
            Text(it, Modifier.semantics { liveRegion = LiveRegionMode.Polite })
            Choice("Refresh") { read(request) }
        }
        val data = page ?: return@Column
        Text(data.title, Modifier.semantics { heading() }, fontWeight = FontWeight.Bold, style = MaterialTheme.typography.headlineSmall)
        if (data.detail.isNotBlank()) Text(data.detail, color = Colors.Muted)
        data.notice?.let { Text(it, color = Colors.Teal) }
        data.searchHint?.let { hint ->
            fun submit() = read(connectionSearch(request, query))
            OutlinedTextField(query, { if (it.codePointCount(0, it.length) <= 96) query = it },
                modifier = Modifier.fillMaxWidth().testTag("connections-search"), label = { Text(hint) },
                singleLine = true, keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { submit() }))
            Choice("Search") { submit() }
        }
        Actions(data.actions, ::read)
        data.groups.forEach { group ->
            Column(verticalArrangement = Arrangement.spacedBy(6.dp), modifier = Modifier.padding(top = 10.dp)) {
                val kind = when (group.kind) {
                    "credits" -> "Credits"
                    "shared" -> "In common"
                    "path" -> "Credit path"
                    "choice" -> "Choices"
                    "interest" -> "Following"
                    else -> "Suggestions"
                }
                Text(kind, color = Colors.Teal, style = MaterialTheme.typography.labelLarge)
                Text(group.title, Modifier.semantics { heading() }, style = MaterialTheme.typography.titleLarge)
                if (group.detail.isNotBlank()) Text(group.detail, color = Colors.Muted)
                Actions(group.actions, ::read)
                group.interest?.let { update ->
                    Choice(if (update.follow) "Follow this reason" else "Unfollow", context = group.title) { change(update) }
                }
            }
            group.items.forEach { card ->
                Surface(color = Colors.Drawer, contentColor = Colors.Text, shape = RoundedCornerShape(10.dp)) {
                    Row(Modifier.fillMaxWidth().padding(12.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        val art = card.open?.art()
                        if (art != null && loader != null && entry.current()) {
                            val picture = MediaArtObject.forCategory(art.category, request = MediaArtRequest(art), fallbackLabel = "No poster")
                            FerrexMediaArt(picture, images[art], loader, null, Modifier.width(64.dp)
                                .aspectRatio(if (art.category == BrowseImageCategory.Episode) 16f / 9f else 2f / 3f),
                                shape = RoundedCornerShape(5.dp), showPlaceholderText = false)
                        }
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(5.dp)) {
                            Text(card.title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                            if (card.subtitle.isNotBlank()) Text(card.subtitle, color = Colors.Muted, style = MaterialTheme.typography.bodySmall)
                            card.reasons.forEach { Text(it, style = MaterialTheme.typography.bodyMedium) }
                            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                card.open?.let { link ->
                                    val focus = if (tv && link.id == trail.current.selection) {
                                        Modifier.focusRequester(returnTarget)
                                    } else Modifier
                                    Choice("Details", focus, context = card.title) {
                                        val route = link.route()
                                        if (!busy && route != null && active() && ContentAccessAuthority.permits(entry.scope, link.library)) {
                                            entry.replace(trail, trail.select(scroll.value, link.id))
                                            if (!onDetails(route)) {
                                                page = null
                                                error = "This title is no longer available. Refresh to check again."
                                            }
                                        }
                                    }
                                }
                                card.actions.forEach { action -> Choice(action.label, context = card.title) { read(action.request) } }
                            }
                        }
                    }
                }
            }
        }
        with(data.coverage) {
            Text("Credits in your library   ·   $filmsWithCredits/$movies films   ·   $seriesWithCredits/$series series   ·   " +
                "$episodesWithCredits/$episodes episodes   ·   $guests episodes with guest credits", color = Colors.Muted, style = MaterialTheme.typography.bodySmall)
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Actions(actions: List<ConnectionAction>, read: (JsonObject) -> Unit) {
    if (actions.isEmpty()) return
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        actions.forEach { action -> Choice(action.label) { read(action.request) } }
    }
}

@Composable
private fun Choice(label: String, modifier: Modifier = Modifier, context: String? = null, press: () -> Unit) {
    var focused by remember { mutableStateOf(false) }
    OutlinedButton(
        press, modifier.onFocusChanged { focused = it.isFocused }
            .semantics { if (context != null) contentDescription = "$label, $context" },
        colors = ButtonDefaults.outlinedButtonColors(
            containerColor = if (focused) Colors.Teal else Colors.Drawer,
            contentColor = if (focused) Colors.Canvas else Colors.Text,
        ),
        border = BorderStroke(if (focused) 2.dp else 1.dp, if (focused) Colors.Text else Colors.Teal.copy(alpha = .45f)),
        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
        shape = RoundedCornerShape(8.dp),
    ) { Text(label) }
}
