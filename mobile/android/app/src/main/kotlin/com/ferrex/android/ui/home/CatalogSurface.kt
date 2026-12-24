package com.ferrex.android.ui.home

import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.ferrex.android.core.browse.*
import com.ferrex.android.ui.player.CatalogPlayer
import com.ferrex.connectivity.CatalogTitle
import com.ferrex.connectivity.ContentId
import com.ferrex.presentation.core.CatalogAction
import com.ferrex.presentation.core.CatalogRoute
import com.ferrex.presentation.core.CatalogVisit
import com.ferrex.presentation.ffi.catalogAction
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

internal typealias OpenViewing = suspend (ContentId, String, String?, () -> Boolean) -> Boolean

internal class CatalogLaunch {
    var visible by mutableStateOf(false)
    var created by mutableStateOf<Pair<String, String>?>(null)
}

/** This entry also appears for an account without any movie or series indexes.
 * A login can survive a grant refresh, a browser and its streams cannot. */
@Composable
internal fun CatalogEntry(
    binding: LibraryIndexBinding?,
    transport: LibraryIndexTransport?,
    launch: CatalogLaunch,
    stale: () -> Unit,
    remote: com.ferrex.android.core.remote.RemoteRuntime? = null,
    showButton: Boolean = true,
    viewing: OpenViewing,
) {
    val live = transport as? OkHttpLibraryIndexTransport
    val enabled = binding != null && live?.isCurrent(binding) == true
    var visible by launch::visible
    var created by launch::created
    if (showButton) TextButton(enabled = enabled, onClick = { visible = true }) {
        com.ferrex.android.ui.components.BrowseIcon("catalog", tint = LocalContentColor.current)
        Spacer(Modifier.width(8.dp))
        Text("Personal Videos & catalog")
    }
    if (!visible || !enabled) return
    val open by rememberUpdatedState(viewing)
    val reverify by rememberUpdatedState(stale)
    val browser = remember(binding, live) {
        CatalogBrowser(CatalogNetwork(binding, live), { library ->
            if (live.isCurrent(binding)) {
                created = library?.let { binding.route.identity.serverId to it }
                reverify()
            }
        }, { reference, library, file, valid ->
            open(reference, library, file, valid)
        }, { visible = false; created = null })
    }
    DisposableEffect(browser) { onDispose { browser.close() } }
    LaunchedEffect(browser) {
        val library = created?.takeIf { it.first == binding.route.identity.serverId }?.second
        created = null
        browser.start(library)
        while (true) {
            delay(4_000)
            val screen = browser.state.value
            if (!browser.network.current()) { browser.revoke(); break }
            if (!screen.busy && screen.controls != null && screen.playback == null) {
                browser.act(screen.visit, CatalogCommand.Check)
            }
        }
    }
    // A ready-to-ready grant change can skip the disabled frame. Retire
    // the old dialog, its collected screen and its local inputs together.
    key(browser) { CatalogDialog(browser, remote) }
}

@Composable
internal fun CatalogDialog(browser: CatalogBrowser, remote: com.ferrex.android.core.remote.RemoteRuntime?) {
    val state by browser.state.collectAsState()
    val scope = rememberCoroutineScope()
    val shown = state.visit
    val send: (CatalogCommand) -> Unit = { command -> scope.launch { browser.act(shown, command) } }
    Dialog(
        onDismissRequest = { if (state.playback == null) send(CatalogCommand.Back) },
        properties = DialogProperties(usePlatformDefaultWidth = false, dismissOnClickOutside = false,
            dismissOnBackPress = state.playback == null, securePolicy = androidx.compose.ui.window.SecureFlagPolicy.SecureOn),
    ) {
        Surface(Modifier.fillMaxSize()) {
            val playing = state.playback
            if (playing != null) {
                CatalogPlayer(playing, state.detail?.summary?.title.orEmpty(), remote,
                    back = { send(CatalogCommand.Back) }, revoke = { if (browser.state.value.playback === playing) browser.revoke() })
            } else key(shown.route) { CatalogList(browser, state, send) }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun CatalogList(browser: CatalogBrowser, state: CatalogScreen, send: (CatalogCommand) -> Unit) {
    val route = state.visit.route
    val ready = !state.busy
    val controls = state.controls
    val libraryId = when (route) {
        is CatalogRoute.Titles -> route.library
        is CatalogRoute.Children -> route.library
        is CatalogRoute.Detail -> route.library
        else -> null
    }
    val library = state.libraries.singleOrNull { it.id == libraryId }
    val heading = when (route) {
        CatalogRoute.Create -> "New Personal Videos library"
        CatalogRoute.Libraries -> "Catalog"
        is CatalogRoute.Sharing -> "Manage access"
        is CatalogRoute.Children -> if (route.scheme == "season") "Seasons" else "Episodes"
        else -> library?.name ?: "Library"
    }
    var name by remember { mutableStateOf("") }
    val folders = remember { mutableStateListOf<String>() }
    Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding().padding(horizontal = 20.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            TextButton(onClick = { send(CatalogCommand.Back) }) {
                Text(if (route == CatalogRoute.Libraries) "Close" else "Back")
            }
            Spacer(Modifier.weight(1f))
            TextButton(enabled = ready, onClick = { send(CatalogCommand.Refresh) }) { Text("Refresh") }
        }
        if (state.busy) LinearProgressIndicator(Modifier.fillMaxWidth()) else Spacer(Modifier.height(4.dp))
        LazyColumn(Modifier.fillMaxWidth().weight(1f), verticalArrangement = Arrangement.spacedBy(12.dp),
            contentPadding = PaddingValues(vertical = 16.dp)) {
            item { Text(heading, style = MaterialTheme.typography.headlineSmall) }
            state.notice?.let { notice -> item { Text(notice, color = MaterialTheme.colorScheme.primary) } }
            when (route) {
                CatalogRoute.Libraries -> {
                    if (controls?.create == true) item {
                        Button(onClick = { send(CatalogCommand.Go(CatalogRoute.Create)) }, enabled = ready) {
                            Text("New Personal Videos library")
                        }
                    }
                    if (ready && state.libraries.isEmpty() && controls != null) item { Text("No libraries available.") }
                    items(state.libraries, key = { it.id }) { folder ->
                        ListItem(
                            headlineContent = { Text(folder.name) },
                            supportingContent = { Text(when {
                                !folder.enabled -> "Unavailable"
                                folder.id in controls?.owned.orEmpty() -> "Private · You manage access"
                                folder.isPrivate -> "Shared with you"
                                else -> folder.family.replace('_', ' ').replaceFirstChar(Char::uppercase)
                            }) },
                            modifier = Modifier.clickable(enabled = ready && folder.enabled) {
                                send(CatalogCommand.Go(CatalogRoute.Titles(folder.id)))
                            },
                        )
                    }
                }
                CatalogRoute.Create -> {
                    item {
                        Text("Only you can see this library until you grant access. Choose folders on the server. Ferrex reads the original files in place.")
                        OutlinedTextField(name, { name = it }, label = { Text("Library name") },
                            singleLine = true, modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp))
                        folders.toList().forEach { path ->
                            TextButton(onClick = { folders.remove(path) }) { Text("Remove $path") }
                        }
                        Button(onClick = { send(CatalogCommand.Create(name.trim(), folders.toList())) },
                            enabled = ready && name.isNotBlank() && folders.isNotEmpty()) { Text("Create private library") }
                        Text("Server folders /" + state.parent, modifier = Modifier.padding(top = 20.dp),
                            style = MaterialTheme.typography.titleMedium)
                        if (state.parent.isNotEmpty()) TextButton(enabled = ready,
                            onClick = { send(CatalogCommand.Folders(state.parent.substringBeforeLast('/', ""))) }) { Text("Up one folder") }
                    }
                    if (ready && state.sources.isEmpty()) item { Text("No folders here. Go up to select this folder.") }
                    items(state.sources) { folder ->
                        val path = listOf(state.parent, folder.name).filter(String::isNotEmpty).joinToString("/")
                        ListItem(headlineContent = { Text(folder.name) },
                            supportingContent = { if (!folder.selectable) Text("Contains another library") },
                            trailingContent = {
                                if (folder.selectable) TextButton(enabled = ready, onClick = {
                                    if (!folders.remove(path)) folders.add(path)
                                }) { Text(if (path in folders) "Remove" else "Choose") }
                            },
                            modifier = Modifier.clickable(enabled = ready) { send(CatalogCommand.Folders(path)) })
                    }
                }
                is CatalogRoute.Titles, is CatalogRoute.Children -> {
                    if (route is CatalogRoute.Titles && library != null && library.id in controls?.owned.orEmpty()) item {
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            if (controls?.scan == true) Button(enabled = ready, onClick = { send(CatalogCommand.Scan) }) {
                                Text("Scan folders")
                            }
                            OutlinedButton(enabled = ready, onClick = { send(CatalogCommand.Go(CatalogRoute.Sharing(route.library))) }) {
                                Text("Manage access")
                            }
                        }
                    }
                    if (ready && state.page?.titles?.isEmpty() == true) item {
                        Text(if (library?.id in controls?.owned.orEmpty()) "Scan your folders to find videos." else "No titles yet.")
                    }
                    items(state.page?.titles.orEmpty(), key = { it.target.item }) { title ->
                        ListItem(headlineContent = { Text(title.title) }, leadingContent = {
                            CatalogCover(browser, state.visit, title, Modifier.size(width = 112.dp, height = 74.dp))
                        }, supportingContent = { Text(if (title.available) title.kindLabel() else "Unavailable") },
                            modifier = Modifier.clickable(enabled = ready) {
                                send(CatalogCommand.Go(CatalogRoute.Detail(title.target.library, title.target.item)))
                            })
                    }
                }
                is CatalogRoute.Sharing -> {
                    item {
                        Text("Share with a server account. Other library restrictions still apply.")
                        OutlinedTextField(name, { name = it }, label = { Text("Exact username") },
                            singleLine = true, modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp))
                        TextButton(enabled = ready, onClick = { send(CatalogCommand.Find(name.trim())) }) {
                            Text(if (name.isBlank()) "List accounts" else "Find account")
                        }
                    }
                    if (ready && state.people.isEmpty()) item { Text("No accounts found.") }
                    items(state.people, key = { it.accountId }) { account ->
                        ListItem(headlineContent = { Text(account.username) },
                            supportingContent = { Text(when {
                                !account.eligible -> "Restricted by server policy"
                                account.shared -> "Has access"
                                else -> "No access"
                            }) },
                            trailingContent = {
                                OutlinedButton(enabled = ready && (account.eligible || account.shared),
                                    onClick = { send(CatalogCommand.Share(account)) }) {
                                    Text(if (account.shared) "Revoke" else "Grant")
                                }
                            })
                    }
                }
                is CatalogRoute.Detail -> state.detail?.let { detail ->
                    val title = detail.summary
                    item {
                        CatalogCover(browser, state.visit, title, Modifier.fillMaxWidth().heightIn(max = 240.dp))
                        Text(title.title, style = MaterialTheme.typography.headlineMedium, modifier = Modifier.padding(top = 12.dp))
                        Text(listOfNotNull(title.kindLabel(), detail.publishedOn, detail.album).joinToString(" · "))
                        val action = catalogAction(title.kind, title.available, true, true)
                        val playable = detail.choices.any { it.playable } && action in
                            setOf(CatalogAction.AUDIO, CatalogAction.VIDEO, CatalogAction.VIEWING)
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            if (action != CatalogAction.EPISODES) {
                                Button(enabled = ready && playable, onClick = { send(CatalogCommand.Play(false)) }) {
                                    Text(when {
                                        action == CatalogAction.UNSUPPORTED -> "Unsupported"
                                        !playable -> "Unavailable"
                                        else -> "Play or resume"
                                    })
                                }
                                if (playable && action != CatalogAction.VIEWING) {
                                    TextButton(enabled = ready, onClick = { send(CatalogCommand.Play(true)) }) { Text("Play from start") }
                                }
                            }
                            if (action in setOf(CatalogAction.VIEWING, CatalogAction.EPISODES)) {
                                val seasons = detail.summary.kind == "tv.series"
                                val order = if (seasons) "season" else "episode"
                                if (action == CatalogAction.EPISODES && order in detail.orderings) {
                                    Button(enabled = ready, onClick = {
                                        send(CatalogCommand.Go(CatalogRoute.Children(route.library, route.item, order)))
                                    }) { Text(if (seasons) "Browse seasons" else "Browse episodes") }
                                }
                                OutlinedButton(enabled = ready, onClick = { send(CatalogCommand.Inspect) }) {
                                    Text("Full details")
                                }
                            }
                        }
                    }
                    items(detail.choices) { Text(listOfNotNull(it.label, it.content.replace('_', ' '),
                        if (!it.available) "Unavailable" else if (!it.playable) "Unsupported playback" else null).joinToString(" · ")) }
                    items(detail.credits) { Text(it.name + " · " + it.role) }
                }
                is CatalogRoute.Playing -> Unit
            }
            if (state.more || state.earlier) item {
                Row {
                    TextButton(enabled = ready && state.earlier, onClick = { send(CatalogCommand.Previous) }) { Text("Previous") }
                    TextButton(enabled = ready && state.more, onClick = { send(CatalogCommand.Next) }) { Text("Next") }
                }
            }
        }
    }
}

private fun CatalogTitle.kindLabel() = kind.substringAfterLast('.').replace('_', ' ').replaceFirstChar(Char::uppercase)

@Composable
private fun CatalogCover(browser: CatalogBrowser, visit: CatalogVisit, title: CatalogTitle, modifier: Modifier) {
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
