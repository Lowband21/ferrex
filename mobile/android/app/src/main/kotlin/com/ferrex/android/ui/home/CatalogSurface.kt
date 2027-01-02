package com.ferrex.android.ui.home

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.LocalRestorations
import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.ferrex.android.ui.components.PhonePageColumn
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.CollectionCaller
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.collections.CollectionSaveController
import com.ferrex.android.core.collections.CollectionSaveTarget
import com.ferrex.android.ui.player.CatalogPlayer
import com.ferrex.android.core.playback.service.MusicOutput
import com.ferrex.android.core.playback.PlaybackControl
import com.ferrex.connectivity.CatalogTitle
import com.ferrex.connectivity.RoomAction
import com.ferrex.connectivity.MusicRoom
import com.ferrex.connectivity.CatalogFolder
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import androidx.activity.compose.BackHandler
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.window.SecureFlagPolicy
import kotlinx.coroutines.CoroutineScope
import com.ferrex.presentation.core.CatalogAction
import com.ferrex.presentation.core.CatalogVisit
import com.ferrex.presentation.core.CatalogRoute
import com.ferrex.presentation.ffi.catalogAction
import com.ferrex.presentation.ffi.dialogueChoices
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** The movie/series index remains the sole source of their persisted routes.
 * Catalog pages follow the selected library and the current grant. */
internal enum class LibraryTypeChoice(val label: String, val preset: String? = null) {
    Movies("Movies"), Series("Series"), PersonalVideos("Personal Videos"),
    Music("Music", "music"), Anime("Anime", "mixed_video");

    companion object {
        fun offered(screen: CatalogScreen?) = entries.filter {
            when (it) {
                Movies, Series -> true
                PersonalVideos -> screen?.controls?.create == true
                Music, Anime -> it.preset?.let { preset -> preset in screen?.controls?.presets.orEmpty() } == true
            }
        }
        fun forFolder(folder: CatalogFolder) = when (folder.family) {
            "movies" -> Movies
            "tvshows" -> Series
            "music" -> Music
            "mixed_video" -> Anime
            else -> PersonalVideos
        }
    }
}

internal data class LibraryChoice(
    val id: String, val name: String, val kind: LibraryTypeChoice, val folder: CatalogFolder? = null,
) {
    override fun toString() = "LibraryChoice"
}

internal fun libraryChoices(indexed: List<LibraryInfo>, screen: CatalogScreen?): List<LibraryChoice> {
    val normal = indexed.distinctBy { it.id }.mapNotNull { row ->
        val type = when (row.kind) {
            LibraryKind.Movies -> LibraryTypeChoice.Movies
            LibraryKind.Series -> LibraryTypeChoice.Series
            else -> return@mapNotNull null
        }
        LibraryChoice(row.id, row.name, type)
    }
    val personal = screen?.browseLibraries.orEmpty()
    if (personal.isEmpty()) return normal
    return (normal + personal.map { LibraryChoice(it.id, it.name, LibraryTypeChoice.forFolder(it), it) })
        .distinctBy { it.id }.sortedWith(compareBy({ it.name.lowercase() }, { it.id }))
}

/** Open the first regular library for accounts without indexed video. Never
 * open a private folder or override a title selected in Home or Search. */
@Composable
internal fun OpenRegularLibrary(choices: PersonalLibraries?, noIndexedLibraries: Boolean, albumsFirst: Boolean = false) {
    val current = choices?.screen ?: return
    val first = current.firstRegularLibrary
    var attempted by remember(choices.browser) { mutableStateOf(current.selected != null) }
    LaunchedEffect(choices.browser, noIndexedLibraries, first?.id) {
        if (first != null && noIndexedLibraries && !attempted &&
            choices.browser.state.value.firstRegularLibrary == first) {
            attempted = true
            choices.select(first, albumsFirst)
        }
    }
}

/** Every callback captures the visit that drew it. A later account or
 * another choice in the picker invalidates even a late Play response. */
internal class PersonalLibraries(
    val browser: CatalogBrowser,
    private val observed: State<CatalogScreen>,
    private val scope: CoroutineScope,
    private val collections: CollectionSaveController? = null,
) {
    fun canSave(detail: com.ferrex.connectivity.CatalogDetail): Boolean =
        collections != null && detail.collectionVideo != null && detail.summary.kind in setOf("film.movie", "tv.series")

    fun save(visit: CatalogVisit) {
        val current = browser.state.value
        val detail = current.detail ?: return
        if (!canSave(detail) || !browser.network.current() || current.visit != visit || current.busy) return
        val media = CollectionMediaId(detail.summary.kind.substringAfterLast('.'), detail.collectionVideo ?: return)
        collections?.open(CollectionSaveTarget(media, detail.summary.title, CollectionCaller(null, "catalog")))
    }
    val screen get() = observed.value
    fun send(visit: CatalogVisit, command: CatalogCommand) {
        scope.launch { browser.act(visit, command) }
    }
    fun queue(visit: CatalogVisit, next: Boolean) {
        val output = MusicOutput.session.value ?: return
        val detail = screen.detail ?: return
        if (!output.browser.accepts(browser, detail)) return
        val playing = output.browser.state.value.visit
        scope.launch { browser.addToQueue(visit) { rows -> output.insert(playing, rows, next) } }
    }
    fun reveal(title: CatalogTitle, play: Boolean = false) { scope.launch { browser.reveal(title, play) } }
    fun select(folder: CatalogFolder, albumsFirst: Boolean = false) { scope.launch { browser.select(folder, albumsFirst) } }
    fun open(visit: CatalogVisit, title: CatalogTitle, play: Boolean = false) {
        scope.launch { browser.show(visit, title, play) }
    }
}

@Composable
internal fun rememberPersonalLibraries(
    binding: LibraryIndexBinding?,
    transport: LibraryIndexTransport?,
    collections: CollectionSaveController? = null,
    stale: (String?) -> Unit,
): PersonalLibraries? {
    val live = transport as? OkHttpLibraryIndexTransport ?: return null
    if (binding == null || !live.isCurrent(binding)) return null
    val reverify by rememberUpdatedState(stale)
    // Ordinary titles are already handled by their normal grid and planner.
    val browser = remember(binding, live) {
        runCatching {
            CatalogBrowser(CatalogNetwork(binding, live), { created ->
                if (live.isCurrent(binding)) reverify(created)
            }, { _, _, _, _ -> false }, {})
        }.getOrNull()
    } ?: return null
    DisposableEffect(browser) { onDispose { browser.close() } }
    val restorations by rememberUpdatedState(LocalRestorations.current)
    LaunchedEffect(browser) {
        while (true) {
            val before = restorations
            browser.start()
            while (browser.state.value.controls != null || browser.state.value.browseLibraries.isNotEmpty()) {
                delay(4_000)
                val screen = browser.state.value
                if (!browser.network.current()) { browser.revoke(); return@LaunchedEffect }
                if (!screen.busy && screen.playback == null && (screen.controls != null || screen.browseLibraries.isNotEmpty())) {
                    browser.act(screen.visit, CatalogCommand.Check)
                }
            }
            // Nothing could be read. An outage may be why, so its end is the time to ask again.
            snapshotFlow { restorations }.first { it != before }
        }
    }
    return key(browser) { rememberLibraryActions(browser, collections) }
}

@Composable
internal fun rememberLibraryActions(browser: CatalogBrowser, collections: CollectionSaveController? = null): PersonalLibraries {
    val observed = browser.state.collectAsState()
    val scope = rememberCoroutineScope()
    return remember(browser, observed, scope, collections) { PersonalLibraries(browser, observed, scope, collections) }
}

/** Replacing the old full-window browser must not make private frames
 * available to screenshots or the task switcher. Restore the previous flag. */
@Composable
internal fun ProtectLibraryWindow() {
    val context = LocalContext.current
    DisposableEffect(context) {
        val activity = generateSequence(context) { (it as? android.content.ContextWrapper)?.baseContext }
            .filterIsInstance<android.app.Activity>().firstOrNull()
        val window = activity?.window
        val flag = android.view.WindowManager.LayoutParams.FLAG_SECURE
        val added = window != null && window.attributes.flags and flag == 0
        if (added) window?.addFlags(flag)
        onDispose { if (added) window?.clearFlags(flag) }
    }
}

@Composable
internal fun PersonalPlayback(libraries: PersonalLibraries, remote: com.ferrex.android.core.remote.RemoteRuntime?) {
    val screen = libraries.screen
    val playing = screen.playback ?: return
    val context = LocalContext.current
    var admitted by remember(playing) { mutableStateOf(false) }
    LaunchedEffect(playing) {
        val released = MusicOutput.yieldForNewItem()
        if (libraries.browser.state.value.playback !== playing) return@LaunchedEffect
        if (!released) {
            libraries.browser.act(screen.visit, CatalogCommand.Back)
        } else if (screen.selected?.family == "music" && !playing.playback.video) {
            if (!MusicOutput.start(context, libraries.browser, playing, remote)) {
                libraries.browser.revoke()
            }
        } else {
            admitted = true
        }
    }
    if (!admitted) return
    Dialog(
        onDismissRequest = {},
        properties = DialogProperties(usePlatformDefaultWidth = false, dismissOnClickOutside = false,
            dismissOnBackPress = false,
            securePolicy = if (screen.selected?.isPrivate == true) SecureFlagPolicy.SecureOn else SecureFlagPolicy.Inherit),
    ) {
        Surface(Modifier.fillMaxSize()) {
            key(playing) {
            CatalogPlayer(playing, screen.detail?.summary?.title.orEmpty(), remote, screen.detail?.media,
                order = screen.order, trim = screen.trim, send = { libraries.send(screen.visit, it) },
                saveTiming = { libraries.browser.saveTiming(screen.visit, playing, it) },
                back = { libraries.send(screen.visit, CatalogCommand.Back) },
                revoke = { if (libraries.browser.state.value.playback === playing) libraries.browser.revoke() })
            }
        }
    }
}

/** Keep the current viewport under a detail or player until the same
 * cursor has been verified again. Never put private IDs in saved state. */
@Composable
internal fun rememberPersonalViewport(libraries: PersonalLibraries, wide: Boolean): LazyGridState {
    val screen = libraries.screen
    val library = screen.selected?.id
    val first = screen.page?.titles?.firstOrNull()?.target?.item
    var previous by remember(libraries, library) { mutableStateOf<String?>(null) }
    if (first != null && first != previous) SideEffect { previous = first }
    return remember(libraries, library, wide, first ?: previous) { LazyGridState() }
}

@Composable
internal fun LibraryPageButtons(libraries: PersonalLibraries) {
    val state = libraries.screen
    if (state.more || state.earlier) Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
        TextButton(enabled = !state.busy && state.earlier, onClick = { libraries.send(state.visit, CatalogCommand.Previous) }) { Text("Previous") }
        TextButton(enabled = !state.busy && state.more, onClick = { libraries.send(state.visit, CatalogCommand.Next) }) { Text("Next") }
    }
}

@Composable
internal fun CatalogFeedback(screen: CatalogScreen?) {
    val text = screen?.notice ?: return
    val kind = when (screen.noticeKind) {
        CatalogNoticeKind.Confirmation -> FeedbackKind.Toast
        CatalogNoticeKind.Warning -> FeedbackKind.WarningToast
        CatalogNoticeKind.FailedAction -> FeedbackKind.Alert
    }
    FerrexFeedback(text, kind = kind)
}

@Composable
internal fun PersonalLibraryStatus(libraries: PersonalLibraries, close: () -> Unit) {
    val screen = libraries.screen
    val selected = screen.selected ?: return
    AlertDialog(
        onDismissRequest = close,
        properties = DialogProperties(securePolicy = if (selected.isPrivate) SecureFlagPolicy.SecureOn else SecureFlagPolicy.Inherit),
        title = { Text("Library status") },
        text = {
            Column {
                Text(selected.name)
                Text(LibraryTypeChoice.forFolder(selected).label)
            }
        },
        dismissButton = {
            TextButton(enabled = !screen.busy, onClick = {
                libraries.send(screen.visit, CatalogCommand.Refresh)
                close()
            }) { Text("Refresh") }
        },
        confirmButton = { TextButton(onClick = close) { Text("Close") } },
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PersonalDetails(libraries: PersonalLibraries, modifier: Modifier = Modifier) {
    val screen = libraries.screen
    val sendRoom = rememberRoomSender(libraries)
    val ready = !screen.busy
    val send: (CatalogCommand) -> Unit = { libraries.send(screen.visit, it) }
    BackHandler(enabled = screen.playback == null) { send(CatalogCommand.Back) }
    PhonePageColumn(modifier, verticalArrangement = Arrangement.spacedBy(10.dp), contentPadding = PaddingValues(vertical = 12.dp)) {
        item {
            TextButton(onClick = { send(CatalogCommand.Back) }) { Text("Back") }
        }
        screen.detail?.let { detail ->
            val title = detail.summary
            item {
                if (title.coverPath != null) CatalogCover(libraries.browser, screen.visit, title, Modifier.fillMaxWidth().height(230.dp))
                Text(title.title, style = MaterialTheme.typography.headlineMedium, modifier = Modifier.padding(top = 12.dp))
                if (libraries.canSave(detail)) {
                    TextButton(enabled = ready, onClick = { libraries.save(screen.visit) }) { Text("Save to collection") }
                }
                Text(listOfNotNull(title.kindLabel(), detail.publishedOn, detail.album.takeIf { title.byline == null }).joinToString(" · "))
                if (screen.selected?.family == "music" && detail.media?.video != true) {
                    Text("ReplayGain")
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        listOf("Off", "Track", "Album").forEachIndexed { mode, name ->
                            FilterChip(enabled = ready, selected = mode == screen.leveling,
                                onClick = { libraries.browser.selectLeveling(screen.visit, mode) },
                                label = { Text(name) })
                        }
                    }
                    Text("Listening quality")
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        for (rate in listOf<UShort?>(null, 256u, 128u)) {
                            FilterChip(enabled = ready, selected = rate == screen.audioKbps,
                                onClick = { libraries.browser.selectQuality(screen.visit, rate) },
                                label = { Text(rate?.let { "AAC " + it + " kbps" } ?: "Original") })
                        }
                    }
                }
                val action = catalogAction(title.kind, title.available, true, true)
                val playable = detail.choices.any { it.playable } &&
                    (screen.shelves.isNotEmpty() || action in setOf(CatalogAction.AUDIO, CatalogAction.VIDEO) ||
                        (screen.profileVideo && action == CatalogAction.VIEWING))
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (screen.shelves.isNotEmpty()) PlaylistButton(libraries)
                    if ((screen.controls?.offlineDays?.toInt() ?: 0) > 0 &&
                        (screen.selected?.family in setOf("music", "mixed_video") ||
                            (screen.controls?.profileDownloads == true && title.target.library in screen.controls?.animeProfiles.orEmpty() &&
                                detail.choices.firstOrNull { it.available && it.playable }?.wholeFile == true)) &&
                        (detail.choices.any { it.available && it.playable } || "album" in detail.orderings)) {
                        DownloadButton(libraries, title, "album" in detail.orderings)
                    }
                    val output by MusicOutput.session.collectAsState()
                    if (output?.browser?.accepts(libraries.browser, detail) == true) {
                        TextButton(onClick = { libraries.queue(screen.visit, true) }) { Text("Play next") }
                        TextButton(onClick = { libraries.queue(screen.visit, false) }) { Text("Add to queue") }
                    }
                    if (title.kind.startsWith("music.") && title.kind != "music.folder") {
                        TextButton(enabled = ready, onClick = { send(CatalogCommand.Order("radio")) }) {
                            Text("Start radio")
                        }
                    }
                    val primary = com.ferrex.presentation.ffi.catalogPrimaryOrder(detail.orderings, detail.media?.viewer?.watchOrder)
                    if (title.kind in setOf("tv.series", "tv.franchise") && (screen.seriesOrders || screen.selected?.family == "mixed_video")) {
                        if (title.kind == "tv.series" && !screen.seriesOrders) detail.media?.viewer?.let { viewer ->
                            TextButton(enabled = ready, onClick = { send(CatalogCommand.EpisodeTitles) }) {
                                Text(if (viewer.hideEpisodeTitles) "Show unwatched titles and images" else "Hide unwatched titles and images")
                            }
                        }
                        val options = detail.orderings.filter { it != "season" && it != "extras" }
                        if (options.isNotEmpty()) {
                            Text(if (screen.seriesOrders) "Up Next" else "Play and Up Next")
                            options.forEach { key ->
                                FilterChip(selected = key == primary, enabled = ready,
                                    onClick = { send(CatalogCommand.ChooseOrder(key)) },
                                    label = { Text(schemeLabel(key)) })
                            }
                        }
                    }
                    if (primary != null && !screen.seriesOrders) {
                        val label = when (primary) {
                            "album" -> "Play album"
                            "episode" -> "Play season"
                            "story" -> "Play in story order"
                            else -> "Play " + schemeLabel(primary).lowercase()
                        }
                        Button(enabled = ready, onClick = { send(CatalogCommand.Order(primary)) }) { Text(label) }
                    }
                    detail.orderings.forEach { scheme ->
                        val target = title.target
                        TextButton(enabled = ready, onClick = {
                            send(CatalogCommand.Go(CatalogRoute.Children(target.library, target.item, scheme)))
                        }) { Text(schemeLabel(scheme)) }
                    }
                    val audio = title.kind == "music.recording" && detail.media?.video != true
                    if (detail.choices.isNotEmpty()) Button(enabled = ready && playable, onClick = { send(CatalogCommand.Play(audio)) }) {
                        Text(when {
                            playable && title.kind == "music.recording" -> if (detail.media?.video == true) "Watch" else "Listen"
                            !playable && action == CatalogAction.UNSUPPORTED -> "Unsupported"
                            !playable -> "Unavailable"
                            else -> "Play or resume"
                        })
                    }
                    if (playable && (!audio || (detail.media?.viewer?.positionMs ?: 0uL) > 0uL)) {
                        TextButton(enabled = ready, onClick = { send(CatalogCommand.Play(!audio)) }) {
                            Text(if (audio) "Resume track" else "Play from start")
                        }
                    }
                }
            }
            detail.media?.viewer?.let { viewer ->
                item {
                    if (!screen.profileVideo) FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        FilterChip(enabled = ready, selected = viewer.favorite, onClick = {
                            send(CatalogCommand.EditViewer(!viewer.favorite, viewer.rating, viewer.lyricOffsetMs, viewer.dialogue))
                        }, label = { Text(if (viewer.favorite) "Favorited" else "Favorite") })
                        for (score in 1..5) {
                            val selected = viewer.rating.toInt() == score
                            FilterChip(enabled = ready, selected = selected, onClick = {
                                send(CatalogCommand.EditViewer(viewer.favorite, (if (selected) 0 else score).toUByte(), viewer.lyricOffsetMs, viewer.dialogue))
                            }, label = { Text("$score ★") })
                        }
                    }
                    if (screen.seriesOrders || screen.selected?.family == "mixed_video") {
                        val tags = requireNotNull(detail.media)
                        val choices = remember(tags) { dialogueChoices(tags.languages, tags.subtitles,
                            viewer.dialogue ?: viewer.inheritedDialogue) }
                        Text("Audio and subtitles")
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                            choices.forEach { choice ->
                                FilterChip(enabled = ready, selected = choice.code == viewer.dialogue, onClick = {
                                    send(CatalogCommand.EditViewer(viewer.favorite, viewer.rating, viewer.lyricOffsetMs, choice.code))
                                }, label = {
                                    val inherited = choice.code != null && viewer.dialogue == null && choice.code == viewer.inheritedDialogue
                                    Text(choice.label + if (inherited) " (inherited)" else "")
                                })
                            }
                        }
                    }
                    if (viewer.plays > 0uL) Text(viewer.plays.toString() + " completed plays")
                }
            }
            detail.media?.let { info ->
                item {
                    val labels = listOfNotNull(
                        info.series, info.season?.let { "Season $it" }, info.episode?.let { "Episode $it" },
                        info.absolute?.let { "Absolute $it" }, info.disc?.let { "Disc $it" },
                        info.track?.let { "Track $it" }, info.quality.takeIf { it.isNotEmpty() },
                    ) + info.descriptors + info.genres + info.aliases
                    if (labels.isNotEmpty()) Text(labels.joinToString(" · "))
                    info.synopsis?.let { Text(it, style = MaterialTheme.typography.bodyLarge) }
                    if (info.languages.isNotEmpty()) Text("Audio · " + info.languages.joinToString())
                    if (info.subtitles.isNotEmpty()) Text("Subtitles · " + info.subtitles.joinToString())
                }
                items(info.rooms, key = { it.key }) { room ->
                    var expanded by remember(room.key) { mutableStateOf(false) }
                    Box {
                        TextButton(enabled = ready, onClick = { expanded = true }) { Text("Music Assistant · " + room.name) }
                        DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
                            roomCommands(room, info.rooms).forEach { (command,label) ->
                                DropdownMenuItem(text = { Text(label) }, onClick = {
                                    expanded = false
                                    sendRoom(command)
                                })
                            }
                        }
                    }
                }
                items(detail.themes) { credit ->
                    TextButton(enabled = ready, onClick = {
                        if (libraries.browser.state.value.visit == screen.visit) libraries.reveal(credit.song)
                    }) { Text(listOfNotNull("Music", credit.role, credit.song.title, credit.song.byline).joinToString(" · ")) }
                }
                items(info.related) { related ->
                    TextButton(enabled = ready, onClick = {
                        send(CatalogCommand.Go(CatalogRoute.Detail(title.target.library, related.item)))
                    }) {
                        val mode = if (title.kind == "music.release") "Edition" else if (title.kind == "tv.episode") "Version" else if (related.video) "Video" else "Audio"
                        val cut = if (title.kind == "music.release") "View track list" else if (related.sameTimeline) "Linked timing" else "Separate cut"
                        Text("$mode · ${related.title} · $cut")
                    }
                }
            }
            items(detail.choices) { Text(listOfNotNull(it.label, it.content.replace('_', ' '),
                if (!it.available) "Unavailable" else if (!it.playable) "Unsupported playback" else null).joinToString(" · ")) }
            items(detail.credits) { Text(it.name + " · " + it.role) }
        }
    }
}

internal fun CatalogTitle.kindLabel() = if (available && gapFrom != null) "Numbering gap" else if (available) byline ?: kind.substringAfterLast('.').replace('_', ' ').replaceFirstChar(Char::uppercase) else "Unavailable"

@Composable
internal fun CatalogCover(browser: CatalogBrowser, visit: CatalogVisit, title: CatalogTitle, modifier: Modifier) {
    if (title.coverPath == null) return
    // No saved state, disk image loader or cache shared across users. A new
    // revision invalidates the old bitmap even before the next response.
    key(browser, title.target, title.revision, title.coverPath) {
        val bitmap by produceState<android.graphics.Bitmap?>(null, visit.serial) {
            if (value != null) return@produceState
            val bytes = browser.cover(visit, title) ?: return@produceState
            val image = withContext(Dispatchers.Default) {
                val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
                BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
                if (options.outWidth !in 1..16384 || options.outHeight !in 1..16384) return@withContext null
                options.inJustDecodeBounds = false
                while (maxOf(options.outWidth, options.outHeight) / options.inSampleSize.coerceAtLeast(1) > 960) {
                    options.inSampleSize = options.inSampleSize.coerceAtLeast(1) * 2
                }
                BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
            }
            if (browser.state.value.visit == visit && browser.network.current()) value = image
        }
        bitmap?.let {
            Image(it.asImageBitmap(), contentDescription = null, contentScale = ContentScale.Fit,
                modifier = modifier.clip(RoundedCornerShape(10.dp)).background(MaterialTheme.colorScheme.surfaceVariant))
        }
    }
}

internal fun schemeLabel(code: String) = when (code) {
    "album" -> "Tracks"
    "folders" -> "Folders"
    "season" -> "Seasons"
    "episode" -> "Episodes"
    "top" -> "Most played"
    "story" -> "Story order"
    "release" -> "Release order"
    "disc" -> "Disc order"
    "chronological" -> "Chronological order"
    "broadcast" -> "Broadcast order"
    "absolute" -> "Absolute order"
    "extras" -> "Optional extras"
    else -> code.replace('_', ' ').replaceFirstChar(Char::uppercase)
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun CatalogBrowseControls(libraries: PersonalLibraries) {
    val screen = libraries.screen
    val send: (CatalogCommand) -> Unit = { libraries.send(screen.visit, it) }
    val route = screen.visit.route
    if (route is CatalogRoute.Children) {
        BackHandler { send(CatalogCommand.Back) }
        TextButton(onClick = { send(CatalogCommand.Back) }) { Text("‹ Back · " + schemeLabel(route.scheme)) }
    } else if (route is CatalogRoute.Titles && (screen.profileVideo || screen.shelves.isNotEmpty())) {
        var query by remember(libraries, route.library, screen.search) { mutableStateOf(screen.search) }
        Row(Modifier.fillMaxWidth(), verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
            OutlinedTextField(value = query, onValueChange = { if (it.toByteArray().size <= 256) query = it },
                singleLine = true, modifier = Modifier.weight(1f), placeholder = { Text("Search this library") })
            TextButton(enabled = !screen.busy, onClick = { send(CatalogCommand.Browse(screen.shelf, query)) }) {
                Text("Search")
            }
        }
        if (screen.profileVideo) return
        Row(modifier = Modifier.horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            if (screen.controls?.resumeQueue == true) {
                TextButton(enabled = !screen.busy, onClick = { send(CatalogCommand.ResumeQueue) }) { Text("Resume queue") }
                TextButton(enabled = !screen.busy && MusicOutput.selected() == null,
                    onClick = { send(CatalogCommand.MoveQueue) }) { Text("Move playback here") }
            }
            PlaylistButton(libraries)
            screen.shelves.forEach { view ->
                FilterChip(selected = view == screen.shelf, enabled = !screen.busy,
                    onClick = {
                        if (view != screen.shelf && query == screen.search) query = ""
                        send(CatalogCommand.Browse(view, query))
                    },
                    label = { Text(schemeLabel(view)) })
            }
        }
        val terms = screen.page?.terms.orEmpty().distinct()
        if (terms.isNotEmpty()) {
            Row(modifier = Modifier.horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                if (screen.search.isNotEmpty()) {
                    TextButton(enabled = !screen.busy, onClick = {
                        query = ""
                        send(CatalogCommand.Browse(screen.shelf, ""))
                    }) { Text("Clear filter") }
                }
                terms.forEach { term ->
                    FilterChip(selected = term == screen.search, enabled = !screen.busy,
                        onClick = {
                            query = term
                            send(CatalogCommand.Browse(screen.shelf, term))
                        },
                        label = { Text(term) })
                }
            }
        }
    }
}

/** The service has no Activity or screen callback. This surface can detach,
 * reattach on a new Activity and switch tabs without changing the queue. */
@Composable
internal fun MusicPlaybackBar() {
    val active by MusicOutput.session.collectAsState()
    val session = active ?: return
    val expanded by session.expanded.collectAsState()
    val screen by session.browser.state.collectAsState()
    val stream = screen.playback ?: return
    if (!session.current() || screen.selected?.family != "music") return
    val title = screen.detail?.summary?.title.orEmpty()
    val stop = { MusicOutput.stop(session) }
    if (expanded || stream.playback.video) {
        Dialog(onDismissRequest = {},
            properties = DialogProperties(usePlatformDefaultWidth = false, dismissOnClickOutside = false,
                dismissOnBackPress = false)) {
            Surface(Modifier.fillMaxSize()) {
                key(stream) {
                    CatalogPlayer(stream, title, session.remote, screen.detail?.media, order = screen.order,
                        send = session::send, music = session,
                        saveTiming = { session.browser.saveTiming(screen.visit, stream, it) },
                        back = stop, revoke = stop)
                }
            }
        }
    } else {
        var playing by remember(session, stream) { mutableStateOf(session.player.playWhenReady) }
        DisposableEffect(session, stream) {
            val listener = object : androidx.media3.common.Player.Listener {
                override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) { playing = playWhenReady }
            }
            session.player.addListener(listener)
            onDispose { if (MusicOutput.session.value === session) session.player.removeListener(listener) }
        }
        androidx.compose.ui.window.Popup(alignment = androidx.compose.ui.Alignment.BottomCenter) {
            Surface(Modifier.navigationBarsPadding().padding(bottom = 78.dp, start = 12.dp, end = 12.dp)
                .widthIn(max = 620.dp).fillMaxWidth(), shadowElevation = 8.dp, shape = MaterialTheme.shapes.large) {
                Row(Modifier.padding(horizontal = 10.dp), verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
                    TextButton(onClick = { session.expanded.value = true }, modifier = Modifier.weight(1f)) {
                        Text(title, maxLines = 1)
                    }
                    TextButton(onClick = { session.command(PlaybackControl.SetPlaying(!playing)) }) {
                        Text(if (playing) "Pause" else "Play")
                    }
                    TextButton(onClick = { session.finish() }) { Text("Stop") }
                }
            }
        }
    }
}

internal fun roomCommands(room: MusicRoom, rooms: List<MusicRoom>) = buildList<Pair<CatalogCommand.Room, String>> {
    fun command(action: RoomAction, label: String) { add(CatalogCommand.Room(room, action) to label) }
    command(RoomAction.APPEND, "Add to room queue")
    command(RoomAction.REPLACE, "Replace room queue and play")
    command(RoomAction.PAUSE, "Pause room")
    command(RoomAction.RESUME, "Resume room")
    command(RoomAction.PREVIOUS, "Previous in room")
    command(RoomAction.NEXT, "Next in room")
    command(RoomAction.BACK_TEN, "Back 10 seconds")
    command(RoomAction.FORWARD_TEN, "Forward 10 seconds")
    if (room.volume) {
        command(RoomAction.QUIETER, "Volume down")
        command(RoomAction.LOUDER, "Volume up")
    }
    command(RoomAction.STOP, "Stop room")
    rooms.filter { it.key != room.key }.forEach { to ->
        add(CatalogCommand.Room(room, RoomAction.TRANSFER, to) to ("Move room queue to " + to.name))
    }
}

@Composable
internal fun rememberRoomSender(libraries: PersonalLibraries): (CatalogCommand.Room) -> Unit {
    val screen = libraries.screen
    var pending by remember(libraries, screen.visit, screen.detail?.summary?.target) {
        mutableStateOf<CatalogCommand.Room?>(null)
    }
    pending?.let { command ->
        val room = command.room
        val to = command.destination
        AlertDialog(
            onDismissRequest = { pending = null },
            title = { Text("Replace the queue in " + (to ?: room).name + "?") },
            text = { Text(if (to == null) "Play this selection in " + room.name + "."
                else "Move playback from " + room.name + " to " + to.name + ".") },
            dismissButton = { TextButton(onClick = { pending = null }) { Text("Cancel") } },
            confirmButton = { TextButton(enabled = !screen.busy, onClick = {
                pending = null
                libraries.send(screen.visit, command)
            }) { Text(if (to == null) "Replace and play" else "Move queue") } },
        )
    }
    return { command ->
        if (command.action == RoomAction.REPLACE || command.action == RoomAction.TRANSFER) pending = command
        else libraries.send(screen.visit, command)
    }
}

/** The active library browser opens party titles with the signed-in guest's
 * own directory. Remove the binding on any change of device or login. */
@Composable
internal fun BindCatalogParty(libraries: PersonalLibraries?, remote: com.ferrex.android.core.remote.RemoteRuntime?) {
    val party = remote?.party ?: return
    val browser = libraries?.browser ?: return
    DisposableEffect(party, browser) {
        party.browser = browser
        browser.playlistParty = party
        onDispose {
            if (party.browser === browser) party.browser = null
            if (browser.playlistParty === party) browser.playlistParty = null
        }
    }
}
