package com.ferrex.android.ui.connections

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexFeedbackHost
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.gestures.BringIntoViewSpec
import androidx.compose.foundation.gestures.LocalBringIntoViewSpec
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.compose.ui.platform.LocalDensity
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.components.PhoneBackToTop
import com.ferrex.android.ui.components.depths
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import coil.ImageLoader
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.home.HomeController
import com.ferrex.android.core.home.HomeFeatureState
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.*
import com.ferrex.android.ui.components.RemoteDialogFocus
import com.ferrex.android.ui.theme.ModernBrowseTheme as Colors
import com.ferrex.android.ui.theme.ModernBrowseTypography
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/** Retain only the route, a cover key and reading position across a visit to Details. */
internal class ConnectionEntry(
    val scope: ServerCacheScope,
    val reader: ConnectionReader,
    val frame: ULong,
    val source: JsonObject?,
    private val trails: MutableMap<ULong, ConnectionTrail>,
    private val choices: MutableMap<ULong, DetailChoice> = mutableMapOf(),
    private val admitted: () -> Boolean,
) {
    private var retired = false
    fun retire() { retired = true }
    var images by mutableStateOf(emptySet<ImageRequestKey>())
    var detailImages by mutableStateOf(emptySet<ImageRequestKey>())
    val trail: ConnectionTrail? get() = trails[frame]?.takeIf { source == null || it.owner == source }
    val detailChoice get() = choices[frame]?.takeIf { it.origin == source }
    fun rememberChoice(choice: DetailChoice) {
        if (choice.origin != source) return
        if (choices.size >= 64 && frame !in choices) choices.keys.minOrNull()?.let { choices.remove(it) }
        choices[frame] = choice
    }
    val visible get() = trail != null
    fun current() = !retired && admitted() && ContentAccessAuthority.isCurrent(scope)
    fun open() { source?.let { start(it, null) } }

    /** Details sits above its original route. Back will first reopen the
     * matches only when that exact frame still holds this selection. */
    fun callerLabel(below: ULong?): String? {
        if (below == null || below == frame || !current()) return null
        val step = trails[below]?.current ?: return null
        val selected = step.selection?.takeUnless { step.turn } ?: return null
        val work = (source?.get("source") as? JsonObject)?.get("work") as? JsonObject
        return "Connections".takeIf { work?.get(selected.type.jsonVariant) == JsonPrimitive(selected.id) }
    }

    fun openPoster(route: MediaRouteArgs, cover: ImageRequestKey? = null, backdrop: ImageRequestKey? = null) {
        if (source != null || route.libraryId?.let { ContentAccessAuthority.permits(scope, it) } != true) return
        connectionOrigin(route, null)?.let { start(it, cover, backdrop) }
    }

    /** A Home occurrence has an authorized work ID even before its library cache arrives.
     * A read needs just that ID. Opening a result still requires a verified library. */
    fun openHomePoster(
        controller: HomeController?, session: SignedInSession, row: String, key: String, route: MediaRouteArgs,
    ) {
        if (source != null || !current() ||
            !HomeFeatureState.isCurrentConnection(controller, session, scope, row, key, route)) return
        val occurrence = controller?.admittedState(session.serverUrl, session.user.id, session.sessionKey)?.home
            ?.rows?.firstOrNull { it.row_key == row }?.items?.firstOrNull { it.id == key }
        val work = occurrence?.takeIf { it.media_id.id == route.mediaId && it.media_id.kind == route.mediaType.routeValue }
        val cover = work?.poster_iid?.let { ImageRequestKey(it, BrowseImageCategory.Poster) }
        val backdrop = work?.backdrop_iid?.let { ImageRequestKey(it, BrowseImageCategory.Backdrop) }
        connectionOrigin(route, null)?.let { start(it, cover, backdrop) }
    }

    fun openSuggestion(film: DetailFilm, row: DetailCredits) {
        if (row.entry !== this || !row.permits(film)) return
        connectionOrigin(film.route, null)?.let { start(it, film.art) }
    }

    fun openReason(reason: ConnectionAction) {
        if (source == null || source["source"] != reason.request["source"]) return
        start(reason.request, null)
    }

    private fun start(root: JsonObject, cover: ImageRequestKey?, backdrop: ImageRequestKey? = null) {
        if (!current() || visible) return
        if (trails.size >= 6 && frame !in trails) trails.keys.minOrNull()?.let { trails.remove(it) }
        trails[frame] = ConnectionTrail(root, listOf(ConnectionStep(root, cover = cover, backdrop = backdrop)),
            owner = source ?: root)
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
    val choices = remember(scope, session, repository) { mutableStateMapOf<ULong, DetailChoice>() }
    val source = remember(route, collection) { connectionOrigin(route, collection) }
    if ((route != null || collection != null) && source == null) return null
    if (repository == null || !available || !ContentAccessAuthority.isCurrent(scope)) return null
    if (route != null && route.libraryId?.let { ContentAccessAuthority.permits(scope, it) } != true) return null
    val admitted by rememberUpdatedState(current)
    val entry = remember(scope, session, frame, source, repository) {
        ConnectionEntry(scope, repository.connections, frame, source, trails, choices) { admitted() }
    }
    DisposableEffect(entry) { onDispose { entry.retire() } }
    return entry
}

@Composable
internal fun ConnectionDialog(
    entry: ConnectionEntry?,
    tv: Boolean,
    images: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?,
    detail: DetailLoadResult? = null,
    onDetails: (MediaRouteArgs) -> Boolean,
) {
    if (entry == null || !entry.current()) return
    val trail = entry.trail ?: return
    val sourceImages = detail?.takeIf {
        entry.source != null && trail.current.request["source"] == connectionOrigin(it.route, null)?.get("source")
    }?.let {
        when (it) {
            is DetailLoadResult.Movie -> it.detail.images
            is DetailLoadResult.Series -> it.detail.series.images
            is DetailLoadResult.Season -> it.series?.images
            is DetailLoadResult.Episode -> it.detail.images
            is DetailLoadResult.Missing -> null
        }
    }
    val cover = trail.current.cover ?: if (detail is DetailLoadResult.Episode) sourceImages?.still else sourceImages?.poster
    val backdrop = trail.current.backdrop ?: sourceImages?.backdrop ?: sourceImages?.still
    var turned by remember(entry, trail) { mutableStateOf<Pair<Int, Int>?>(null) }
    val back = { if (turned != null) turned = null else entry.replace(trail, trail.back()) }
    // A dialog creates a new window with the display's default density.
    // Preserve the caller's TV row scale and the viewer's font scale.
    val density = LocalDensity.current
    Dialog(onDismissRequest = back, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        CompositionLocalProvider(LocalDensity provides density) {
            ModernBrowseTypography {
                Surface(
                    color = Colors.Canvas, contentColor = Colors.Text,
                    modifier = Modifier.fillMaxSize().testTag("connections")
                        .semantics { paneTitle = "Connections" },
                ) {
                    val first = remember { FocusRequester() }
                    // Home may still have both images in memory. Only the
                    // active, verified reply can bring them into this window.
                    val allowed = entry.images
                    ConnectionBackground(entry.scope, images, loader, backdrop?.takeIf { it in allowed },
                        cover?.takeIf { it in allowed })
                    Column(Modifier.windowInsetsPadding(WindowInsets.safeDrawing).imePadding()
                        .padding(if (tv) 16.dp else 0.dp).fillMaxSize()) {
                        Row(Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 3.dp),
                            verticalAlignment = Alignment.CenterVertically) {
                            val compact = !tv || density.fontScale >= 1.3f
                            Choice("Back", Modifier.focusRequester(first), icon = "back", iconOnly = compact, press = back)
                            Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
                                verticalAlignment = Alignment.CenterVertically) {
                                if (tv) BrowseIcon("connections", tint = Colors.Teal)
                                Text("Connections", color = Colors.Text, style = MaterialTheme.typography.titleMedium)
                            }
                            Choice("Close", icon = "close", iconOnly = compact) { entry.replace(trail, null) }
                        }
                        key(entry, trail.current.request, trail.steps.size) {
                            FerrexFeedbackHost(tv) {
                                ConnectionResults(entry, trail, images, loader, cover, backdrop, onDetails, tv, first, turned) { turned = it }
                            }
                        }
                    }
                }
            }
        }
    }
}

// A television normally scrolls its focused item toward the top of a list.
// Scroll only as far as needed here to keep the poster above its choices.
@OptIn(ExperimentalFoundationApi::class)
private val KeepPosterInView = object : BringIntoViewSpec {}

@OptIn(ExperimentalLayoutApi::class, ExperimentalFoundationApi::class)
@Composable
private fun ConnectionResults(
    entry: ConnectionEntry,
    trail: ConnectionTrail,
    images: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?,
    cover: ImageRequestKey?,
    backdrop: ImageRequestKey?,
    onDetails: (MediaRouteArgs) -> Boolean,
    tv: Boolean,
    first: FocusRequester,
    turned: Pair<Int, Int>?,
    turn: (Pair<Int, Int>?) -> Unit,
) {
    val jobs = rememberCoroutineScope()
    var page by remember { mutableStateOf<ConnectionPage?>(null) }
    var busy by remember { mutableStateOf(true) }
    var error by remember { mutableStateOf<String?>(null) }
    val scroll = rememberScrollState()
    val navigation = rememberScrollState()
    var section by remember { mutableIntStateOf(trail.current.section) }
    var restore by remember { mutableIntStateOf(trail.current.scroll) }
    var navigationRestore by remember { mutableIntStateOf(trail.current.navigationScroll) }
    val request = trail.current.request
    var query by remember { mutableStateOf((request["text"] as? JsonPrimitive)?.content.orEmpty()) }
    fun active() = entry.current() && entry.trail === trail
    suspend fun refresh() {
        if (!active()) return
        val response = entry.reader.page(entry.scope, request)
        if (!active()) return
        section = section.coerceIn(0, (response?.groups?.lastIndex ?: 0).coerceAtLeast(0))
        page = response
        error = if (response == null) "Check your connection and library access, then refresh. This feature needs a server with Connections." else null
        busy = false
    }
    fun read(next: JsonObject) {
        if (busy || !active()) return
        if (next == request) {
            turn(null)
            busy = true
            jobs.launch { refresh() }
        } else {
            val selected = turned?.let { (group, item) -> page?.groups?.getOrNull(group)?.items?.getOrNull(item)?.open }
            val prior = trail.advance(next, scroll.value, turned?.first ?: section, navigation.value, selected?.id, selected)
            entry.replace(trail, prior)
        }
    }
    fun change(update: ConnectionInterest) {
        if (busy || !active()) return
        turn(null)
        restore = scroll.value
        navigationRestore = navigation.value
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
            navigation.scrollTo(navigationRestore)
            scroll.scrollTo(restore)
        }
    }
    val data = page.takeUnless { busy }
    DisposableEffect(entry, data, cover, backdrop) {
        entry.images = if (data == null) emptySet() else
            (listOfNotNull(cover, backdrop) + data.groups.flatMap { it.items }.mapNotNull { it.open?.art() }).distinct().take(64).toSet()
        onDispose { entry.images = emptySet() }
    }
    if (data == null) {
        RemoteDialogFocus(tv, first)
        Column(Modifier.fillMaxSize().verticalScroll(scroll).padding(24.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp), horizontalAlignment = Alignment.CenterHorizontally) {
            Text(if (busy) "Checking your library…" else error.orEmpty(),
                Modifier.semantics { liveRegion = LiveRegionMode.Polite })
            if (busy) LinearProgressIndicator(Modifier.fillMaxWidth(), color = Colors.Teal)
            else Choice("Refresh", icon = "refresh") { read(request) }
        }
        return
    }

    data.notice?.let { FerrexFeedback(it, kind = FeedbackKind.WarningToast) }
    error?.let { FerrexFeedback("Connections", it, onDismiss = { error = null }) }
    val entryProgress = remember { Animatable(0f) }
    LaunchedEffect(data) { entryProgress.animateTo(1f, tween(200)) }
    val distance = if (trail.returning) (-32).dp else 32.dp
    BoxWithConstraints(Modifier.fillMaxSize().clipToBounds().offset(x = distance * (1f - entryProgress.value))) {
        val scale = LocalDensity.current.fontScale
        val pageInset = 16.dp
        val pairHeight = maxHeight - pageInset * 2
        val wide = maxWidth >= 740.dp && scale < 1.5f && maxHeight >= 300.dp
        // At the largest TV poster setting there is room for the source and
        // one match side by side, but not for a second match in the same row.
        val split = wide || (tv && maxWidth >= 640.dp && maxHeight >= 300.dp && scale < 1.3f)
        val roomBesidePoster = wide || (tv && maxWidth >= 560.dp)
        val indexed = split && data.groups.size > 1 && data.groups.any { it.items.isNotEmpty() }
        val returning = trail.current.selection?.let { id ->
            val index = trail.current.section
            data.groups.getOrNull(index)?.items?.indexOfFirst { it.open?.id == id }
                ?.takeIf { it >= 0 && (!indexed || section == index) }?.let { index to it }
        }
        var jump by remember(data, split, wide) { mutableStateOf<Pair<Int, Int>?>(null) }
        val landing = if (tv && split && data.detail == RelatedTitleDetail &&
            data.groups.getOrNull(section)?.items?.firstOrNull()?.open != null) section to 0 else null
        val target = jump ?: returning ?: landing
        val returnTarget = remember(target) { FocusRequester() }
        val about = remember { FocusRequester() }
        RemoteDialogFocus(tv, when {
            target != null -> returnTarget
            data.profile != null -> about
            else -> first
        })
        // A featured poster pushes Details inward. Otherwise Left can jump
        // diagonally down to See all matches in the same scroll container.
        val sourceTarget = remember { FocusRequester() }
        val cross = landing != null && (indexed || data.actions.isNotEmpty())
        val sourceFocus = if (cross) Modifier.focusRequester(sourceTarget)
            .focusProperties { end = returnTarget } else Modifier
        // Put the choices next to the starting film on short TVs. After a
        // group change both film titles should still be visible together.
        val compactIndex = indexed && !wide && data.detail == RelatedTitleDetail
        val groupLinks: @Composable () -> Unit = {
            Column(Modifier.fillMaxWidth()) {
                Eyebrow("Connections · ${data.groups.size}",
                    Modifier.padding(top = if (compactIndex) 0.dp else 16.dp, bottom = 6.dp))
                data.groups.forEachIndexed { index, group ->
                    GroupLink(group, index, section == index, if (section == index) sourceFocus else Modifier) {
                        turn(null)
                        section = index
                        val position = group.items.indexOfFirst { it.open != null || it.actions.isNotEmpty() }
                        val next = position.takeIf { it >= 0 }?.let { index to it }
                        if (tv && next != null) {
                            if (target == next) returnTarget.requestFocus()
                            jump = next
                        } else jump = null
                        jobs.launch { scroll.scrollTo(0) }
                    }
                }
            }
        }
        val navigationPane: @Composable () -> Unit = {
            Origin(data, wide, cover, images, loader, if (indexed) Modifier else sourceFocus,
                {
                    data.profile?.let { person ->
                        ConnectionAbout(entry, tv, data.title, person, ::active, Modifier.focusRequester(about))
                    }
                },
                query, { query = it }, { read(connectionSearch(request, query)) }, ::read,
                if (compactIndex) groupLinks else null)
            val path = data.groups.singleOrNull()?.takeIf { it.kind == "path" }
            if (wide && path != null && path.detail.isNotBlank()) {
                HorizontalDivider(color = Colors.Muted.copy(alpha = .25f), modifier = Modifier.padding(vertical = 14.dp))
                Text(path.detail, color = Colors.Muted, style = MaterialTheme.typography.bodyMedium)
            }
            if (indexed && !compactIndex) groupLinks()
        }
        val artwork = remember(images, loader) { ConnectionArtwork(images, loader) }
        val results: @Composable () -> Unit = {
            data.groups.forEachIndexed { index, group ->
                if (!indexed || section == index) key(index) {
                    Chapter(group, index, data.groups.size, wide, pairHeight, data.title, turned?.takeIf { it.first == index }?.second,
                        if (tv) scroll else null, ::read, ::change) { position, item, part, flipFocus ->
                        val focus = if (tv && target == (index to position)) Modifier.focusRequester(returnTarget) else Modifier
                        val slot = index to position
                        val restoreTurn = jump == null && trail.current.turn && group.kind != "path" &&
                            item.open != null && item.actions.isNotEmpty()
                        val primary = if (restoreTurn) Modifier else focus
                        val detailsFocus = if (cross && part == CardPart.Full) primary.focusProperties { start = sourceTarget } else primary
                        val turnFocus = (if (restoreTurn) focus else Modifier).focusRequester(flipFocus)
                        ResultCard(item, group, part, wide, roomBesidePoster, artwork, detailsFocus, turnFocus,
                            turned == slot, { turn(if (turned == slot) null else slot) }, ::read) { link ->
                            val route = link.route()
                            if (!busy && route != null && active() && ContentAccessAuthority.permits(entry.scope, link.library)) {
                                val selected = trail.select(scroll.value, link.id, index, navigation.value)
                                entry.replace(trail, selected)
                                if (!onDetails(route)) {
                                    entry.replace(selected, trail)
                                    page = null
                                    error = "This title is no longer available. Refresh to check again."
                                }
                            }
                        }
                    }
                }
            }
            Coverage(data.coverage)
        }
        // Use the same minimal scroll on both sides. Moving to an already
        // visible connection on TV should not push the starting film away.
        val spec = if (tv) KeepPosterInView else LocalBringIntoViewSpec.current
        CompositionLocalProvider(LocalBringIntoViewSpec provides spec) {
            if (split && data.groups.isNotEmpty()) {
                Row(Modifier.fillMaxSize()) {
                    Column(Modifier.fillMaxHeight().fillMaxWidth(if (wide) .35f else .4f)
                        .verticalScroll(navigation).padding(horizontal = if (wide) 18.dp else 12.dp, vertical = 12.dp)) {
                        navigationPane()
                    }
                    Column(Modifier.weight(1f).verticalScroll(scroll)
                        .padding(bottom = if (tv) 0.dp else 72.dp)
                        .padding(horizontal = if (wide) 22.dp else 12.dp, vertical = if (wide) pageInset else 12.dp),
                        verticalArrangement = Arrangement.spacedBy(20.dp)) { results() }
                }
            } else {
                // Keep the scroll layer inside the page gutters. On older Android
                // renderers an edge-to-edge layer can clip the trailing actions.
                Column(Modifier.fillMaxSize().padding(horizontal = 16.dp).verticalScroll(scroll)
                    .padding(bottom = if (tv) 0.dp else 72.dp),
                    verticalArrangement = Arrangement.spacedBy(18.dp)) {
                    Column(Modifier.fillMaxWidth().padding(vertical = 12.dp)) { navigationPane() }
                    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(24.dp)) { results() }
                }
            }
        }
        if (!tv && turned == null) PhoneBackToTop(scroll, scroll::depths) { scroll.animateScrollTo(0) }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Origin(
    page: ConnectionPage,
    wide: Boolean,
    cover: ImageRequestKey?,
    images: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?,
    lastAction: Modifier,
    about: @Composable () -> Unit,
    query: String,
    update: (String) -> Unit,
    submit: () -> Unit,
    read: (JsonObject) -> Unit,
    choices: (@Composable () -> Unit)?,
) {
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(14.dp),
            verticalAlignment = Alignment.CenterVertically) {
            if (cover != null && loader != null && LocalDensity.current.fontScale < 1.45f) {
                OriginPoster(page.title, cover, images[cover] as? ImageResolution.Ready, loader)
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (page.detail == RelatedTitleDetail) {
                    Text("What to watch after", color = Colors.Teal, style = MaterialTheme.typography.bodyMedium)
                }
                Text(page.title, Modifier.semantics { heading() },
                    style = if (wide) MaterialTheme.typography.headlineLarge else MaterialTheme.typography.headlineMedium,
                    fontWeight = androidx.compose.ui.text.font.FontWeight.Bold)
                if (page.detail != RelatedTitleDetail && page.detail.isNotBlank()) Text(page.detail, color = Colors.Muted, style = MaterialTheme.typography.bodyMedium)
            }
        }
        if (page.profile != null) about()
        choices?.invoke()
        page.searchHint?.let { hint ->
            OutlinedTextField(query, { if (it.codePointCount(0, it.length) <= 96) update(it) },
                modifier = Modifier.fillMaxWidth().testTag("connections-search"), label = { Text(hint) },
                singleLine = true, keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { submit() }))
            Choice("Search", icon = "search", prominent = true, press = submit)
        }
        FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp)) {
            page.actions.forEachIndexed { index, action ->
                val view = (action.request["view"] as? JsonPrimitive)?.content
                val icon = when (view) {
                    "choose" -> "search"
                    "trace" -> "connections"
                    "credits" -> "party"
                    "following" -> "collections"
                    "filters" -> "sort-filter"
                    else -> "forward"
                }
                val focus = if (index == page.actions.lastIndex) lastAction else Modifier
                Choice(action.caption(), focus, icon = icon) { read(action.request) }
            }
        }
    }
}
