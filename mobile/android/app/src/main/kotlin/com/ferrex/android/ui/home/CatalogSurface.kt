package com.ferrex.android.ui.home

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import com.ferrex.android.ui.player.CatalogPlayer
import com.ferrex.connectivity.CatalogTitle
import com.ferrex.connectivity.CatalogFolder
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import androidx.activity.compose.BackHandler
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.window.SecureFlagPolicy
import kotlinx.coroutines.CoroutineScope
import com.ferrex.presentation.core.CatalogAction
import com.ferrex.presentation.core.CatalogVisit
import com.ferrex.presentation.ffi.catalogAction
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** The movie/series index remains the sole source of their persisted routes.
 * Personal pages live only for the selected library and the current grant. */
internal enum class LibraryTypeChoice(val label: String) {
    Movies("Movies"), Series("Series"), PersonalVideos("Personal Videos");

    companion object {
        fun offered(screen: CatalogScreen?) =
            if (screen?.controls?.create == true) entries else listOf(Movies, Series)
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
    val personal = screen?.personalLibraries.orEmpty()
    if (personal.isEmpty()) return normal
    return (normal + personal.map { LibraryChoice(it.id, it.name, LibraryTypeChoice.PersonalVideos, it) })
        .distinctBy { it.id }.sortedWith(compareBy({ it.name.lowercase() }, { it.id }))
}

/** Every callback captures the visit that drew it. A later account or
 * another choice in the picker invalidates even a late Play response. */
internal class PersonalLibraries(
    val browser: CatalogBrowser,
    private val observed: State<CatalogScreen>,
    private val scope: CoroutineScope,
) {
    val screen get() = observed.value
    fun send(visit: CatalogVisit, command: CatalogCommand) {
        scope.launch { browser.act(visit, command) }
    }
    fun select(folder: CatalogFolder) { scope.launch { browser.select(folder) } }
    fun open(visit: CatalogVisit, title: CatalogTitle, play: Boolean = false) {
        scope.launch { browser.show(visit, title, play) }
    }
}

@Composable
internal fun rememberPersonalLibraries(
    binding: LibraryIndexBinding?,
    transport: LibraryIndexTransport?,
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
    LaunchedEffect(browser) {
        browser.start()
        while (browser.state.value.controls != null) {
            delay(4_000)
            val screen = browser.state.value
            if (!browser.network.current()) { browser.revoke(); break }
            if (!screen.busy && screen.playback == null && screen.controls != null) {
                browser.act(screen.visit, CatalogCommand.Check)
            }
        }
    }
    return key(browser) { rememberLibraryActions(browser) }
}

@Composable
internal fun rememberLibraryActions(browser: CatalogBrowser): PersonalLibraries {
    val observed = browser.state.collectAsState()
    val scope = rememberCoroutineScope()
    return remember(browser, observed, scope) { PersonalLibraries(browser, observed, scope) }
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
    Dialog(
        onDismissRequest = {},
        properties = DialogProperties(usePlatformDefaultWidth = false, dismissOnClickOutside = false,
            dismissOnBackPress = false, securePolicy = SecureFlagPolicy.SecureOn),
    ) {
        Surface(Modifier.fillMaxSize()) {
            CatalogPlayer(playing, screen.detail?.summary?.title.orEmpty(), remote,
                back = { libraries.send(screen.visit, CatalogCommand.Back) },
                revoke = { if (libraries.browser.state.value.playback === playing) libraries.browser.revoke() })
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
        properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
        title = { Text("Library status") },
        text = {
            Column {
                Text(selected.name)
                Text(LibraryTypeChoice.PersonalVideos.label)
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
                Text(listOfNotNull(title.kindLabel(), detail.publishedOn, detail.album).joinToString(" · "))
                val action = catalogAction(title.kind, title.available, true, true)
                val playable = detail.choices.any { it.playable } && action in setOf(CatalogAction.AUDIO, CatalogAction.VIDEO)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(enabled = ready && playable, onClick = { send(CatalogCommand.Play(false)) }) {
                        Text(when {
                            action == CatalogAction.UNSUPPORTED -> "Unsupported"
                            !playable -> "Unavailable"
                            else -> "Play or resume"
                        })
                    }
                    if (playable) TextButton(enabled = ready, onClick = { send(CatalogCommand.Play(true)) }) { Text("Play from start") }
                }
            }
            items(detail.choices) { Text(listOfNotNull(it.label, it.content.replace('_', ' '),
                if (!it.available) "Unavailable" else if (!it.playable) "Unsupported playback" else null).joinToString(" · ")) }
            items(detail.credits) { Text(it.name + " · " + it.role) }
        }
    }
}

internal fun CatalogTitle.kindLabel() = if (available) kind.substringAfterLast('.').replace('_', ' ').replaceFirstChar(Char::uppercase) else "Unavailable"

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
