package com.ferrex.android.qa

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import com.ferrex.android.ui.collections.PhoneCollectionNameSheet
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil.ImageLoader
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.appearance.SelectedBackgroundHost
import com.ferrex.android.core.auth.connectionRecoveryUi
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.*
import com.ferrex.android.core.mediaart.MediaArtObject
import com.ferrex.android.core.mediaart.MediaArtRequest
import com.ferrex.android.ui.components.FerrexMobileWideMediaCard
import com.ferrex.android.ui.home.HomeDestinationContent
import com.ferrex.android.ui.home.LibraryDestinationContent
import com.ferrex.android.ui.home.MovieIndexUiState
import com.ferrex.android.ui.home.SeriesIndexUiState
import com.ferrex.android.ui.home.PhoneCatalogSectionHeading
import com.ferrex.android.ui.home.PhoneLibraryViewMode
import com.ferrex.android.ui.home.AuthenticatedPhoneShell
import com.ferrex.android.ui.home.PhoneBrowseHeaderPresentation
import com.ferrex.android.ui.home.PhoneBrowsePanels
import com.ferrex.android.core.browse.PhoneShellDestination
import com.ferrex.android.ui.theme.FerrexTheme
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import java.io.File
import java.io.IOException
import java.util.UUID

/**
 * Supplemental authored leaf captures, never authenticated production-journey evidence.
 * Uses production composables and exact local043/044 artwork; no feature controllers,
 * API transports, session runtime, remote images, route admission or playback launch.
 */
class PhoneBrowseLeafQaActivity : ComponentActivity() {
    private val journal = mutableMapOf<String, JsonElement>()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val scene = intent.getStringExtra("scene") ?: "home"
        // This authored host draws dark saved artwork behind the system bars.
        // Keep this policy local: production MainActivity retains its own window behavior.
        if (scene != "browse-editor") enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT),
        )
        val variant = intent.getStringExtra("variant") ?: "normal"
        val layout = intent.getStringExtra("layout") ?: "posters"
        // `shell`: draw the home and browse leaves inside the production phone shell and its bars.
        val shell = intent.getBooleanExtra("shell", false) && scene in setOf("home", "browse")
        val homeActionsMode = AuthoredHomeActionMode.from(intent.getStringExtra("home_actions") ?: "full")
        val continueCaptionCase = AuthoredContinueCaptionCase.from(intent.getStringExtra("continue_caption") ?: "existing")
        journal["boundary"] = JsonPrimitive("Authored leaf QA only; no authenticated journey, server data, admission, watch history or playback claim")
        journal["scene"] = JsonPrimitive(scene)
        journal["variant"] = JsonPrimitive(variant)
        journal["home_actions"] = JsonPrimitive(homeActionsMode.wireName)
        journal["continue_caption"] = JsonPrimitive(continueCaptionCase.wireName)
        journal["continue_long_caption"] = JsonPrimitive(scene == "home" && variant == "long")
        val samples = authoredSamples(variant)
        val resolutions = samples.flatMap { sample ->
            listOfNotNull(sample.card.imageKey?.let { it to sample.poster }, sample.card.backdropKey?.let { it to sample.backdrop })
        }.associate { (key, asset) -> key to ImageResolution.Ready(key, "file:///android_asset/phone-browse-044/$asset", "authored:${key.iid}") }
        val imageLoader = ImageLoader.Builder(this).okHttpClient(OkHttpClient.Builder().addInterceptor {
            throw IOException("Remote images are disabled in authored phone leaf QA")
        }.build()).build()
        setContent {
            DisposableEffect(imageLoader) { onDispose { imageLoader.shutdown() } }
            FerrexTheme {
                ModernBrowseTypography {
                    SelectedBackgroundHost(enabled = true) {
                        val density = LocalDensity.current
                        val insets = WindowInsets.safeDrawing
                        // Read during composition so the journal updates when insets arrive.
                        val safeInsets = listOf(insets.getLeft(density, androidx.compose.ui.unit.LayoutDirection.Ltr), insets.getTop(density), insets.getRight(density, androidx.compose.ui.unit.LayoutDirection.Ltr), insets.getBottom(density))
                        SideEffect {
                            journal["density"] = JsonPrimitive(density.density)
                            journal["font_scale"] = JsonPrimitive(density.fontScale)
                            journal["safe_insets_px"] = JsonArray(safeInsets.map(::JsonPrimitive))
                            writeJournal()
                        }
                        var action by remember { mutableStateOf<String?>(null) }
                        val onAction: (String) -> Unit = {
                            journal["last_callback"] = JsonPrimitive(it)
                            writeJournal()
                            action = it
                        }
                        if (shell) {
                            var shellLayout by remember { mutableStateOf(if (layout == "wide") PhoneLibraryViewMode.Wide else PhoneLibraryViewMode.Posters) }
                            val panels = remember { PhoneBrowsePanels() }
                            AuthenticatedPhoneShell(
                                selectedDestination = if (scene == "browse") PhoneShellDestination.Libraries else PhoneShellDestination.Home,
                                onDestinationSelected = { onAction("destination:${it.name}") },
                                browseHeader = if (scene == "browse") PhoneBrowseHeaderPresentation("Authored Movies", shellLayout,
                                    activeFilterCount = 1, onOpenLibraryChooser = { onAction("library-chooser") },
                                    onOpenSortFilter = { onAction("sort/filter") }, onLayout = { shellLayout = it }, panels = panels,
                                    countLabel = "${samples.size} titles") else null,
                                onOpenDiagnostics = { onAction("diagnostics") },
                            ) { padding ->
                                Box(Modifier.padding(padding)) {
                                    AuthoredPhoneLeaves(scene, layout, samples, resolutions, imageLoader, homeActionsMode, onAction,
                                        longContinueTitle = variant == "long", continueCaptionCase = continueCaptionCase,
                                        layoutOverride = shellLayout, shellPanels = panels)
                                }
                            }
                        } else Column(Modifier.fillMaxSize().safeDrawingPadding().testTag("phone-leaf-qa").onGloballyPositioned {
                            journal["root_bounds_px"] = JsonArray(listOf(it.size.width, it.size.height).map(::JsonPrimitive))
                            writeJournal()
                        }) {
                            // Explicit QA labeling keeps these captures distinct from the production shell.
                            Row(Modifier.fillMaxWidth().height(48.dp).padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                                Text("Authored leaf QA · $scene", fontSize = 12.sp, color = ModernBrowseTheme.Muted)
                            }
                            Box(Modifier.weight(1f)) {
                                AuthoredPhoneLeaves(scene, layout, samples, resolutions, imageLoader, homeActionsMode, onAction,
                                    longContinueTitle = variant == "long", continueCaptionCase = continueCaptionCase)
                            }
                        }
                        action?.let { callback ->
                            AlertDialog(onDismissRequest = { action = null }, title = { Text("Authored callback") },
                                text = { Text("$callback\n\nCallback recorded. No authentication check, network action or playback occurred.") },
                                confirmButton = { TextButton(onClick = { action = null }) { Text("Return") } })
                        }
                        if (scene == "naming-sheet") {
                            var draft by rememberSaveable { mutableStateOf("Restored international favourites") }
                            var open by rememberSaveable { mutableStateOf(true) }
                            if (open) PhoneCollectionNameSheet(
                                heading = "Name collection", title = draft,
                                error = if (variant == "long") "A collection with this name already exists. Choose another name to keep this selection." else null,
                                canEdit = true, canConfirm = draft.isNotBlank(), message = null,
                                confirmLabel = "Save collection", onChange = { draft = it },
                                onConfirm = { onAction("Save collection: $draft"); open = false },
                                onCancel = { open = false },
                            )
                        }
                        if (scene == "browse-editor") {
                            AuthoredBrowseEditorDialog(legacy = intent.getStringExtra("dialog_measurement") == "legacy") { values ->
                                journal.putAll(values); writeJournal()
                            }
                        }
                    }
                }
            }
        }
    }

    private fun writeJournal() {
        File(filesDir, "phone-browse-leaf-qa-journal.json").writeText(JsonObject(journal.toMap()).toString())
    }

    private fun authoredSamples(variant: String): List<AuthoredPhoneSample> {
        val media = assets.open("phone-browse-044/catalog.json").bufferedReader().use { Json.parseToJsonElement(it.readText()).jsonObject.getValue("media").jsonArray }
        return media.mapIndexed { index, element ->
            val row = element.jsonObject
            val slug = row.getValue("id").jsonPrimitive.content
            val id = UUID.nameUUIDFromBytes("authored-phone:$slug".toByteArray()).toString()
            val poster = row.getValue("poster").jsonPrimitive.content
            val backdrop = row.getValue("backdrop").jsonPrimitive.content
            val year = row.getValue("year").jsonPrimitive.content
            val runtime = row.getValue("runtime_minutes").jsonPrimitive.int
            val title = row.getValue("title").jsonPrimitive.content + if (variant == "long" && index == 0) " — Restored international edition with an intentionally long title" else ""
            val card = LibraryMediaCard("movie:$MOVIE_LIBRARY:$id", title, "$year · ${runtime}m", "Authored Movies",
                MediaRouteArgs(BrowseMediaType.Movie, id, MOVIE_LIBRARY, BrowseSourceSurface.LibraryGrid),
                if (variant == "missing") null else ImageRequestKey("authored-poster:$slug", BrowseImageCategory.Poster), null, year,
                backdropKey = if (variant == "missing") null else ImageRequestKey("authored-backdrop:$slug", BrowseImageCategory.Backdrop))
            AuthoredPhoneSample(slug, card, if (variant == "sparse") null else BrowseMediaPresentation(year, runtime,
                row.getValue("genres").jsonArray.map { it.jsonPrimitive.content }, row.getValue("synopsis").jsonPrimitive.content.let { if (variant == "long" && index == 0) "$it $it" else it }), poster, backdrop)
        }
    }
}

/** Existing debug host only: real editor/window, authored controls, no transport or admission. */
@Composable
private fun AuthoredBrowseEditorDialog(legacy: Boolean, record: (Map<String, JsonElement>) -> Unit) {
    var selection by remember { mutableStateOf(LibraryBrowseSelection()) }
    var open by remember { mutableStateOf(true) }
    if (!open) return
    val parsed = selection.inputs?.parse(selection.draft)
    val state = LibraryBrowseControlsState(library = LibraryInfo(MOVIE_LIBRARY, "Authored Movies", LibraryKind.Movies),
        selection = selection, capabilities = LibraryIndexCapabilities(1, true, true,
            BrowseSortField.entries.map { it.wire }, BrowseFilterField.entries.map { it.capability }, 100000),
        draftError = parsed?.errors?.values?.firstOrNull(), inputErrors = parsed?.errors.orEmpty())
    val callbacks = LibraryBrowseControlsCallbacks(onDraftChange = { value ->
        val inputs = selection.inputs?.mergeTypedChanges(selection.draft, value)
        selection = selection.copy(draft = inputs?.parse(value)?.query ?: value, inputs = inputs)
    }, onInput = { intent ->
        val previous = selection.inputs ?: LibraryBrowseDraftInputs.from(selection.draft)
        val inputs = when (intent) {
            is BrowseDraftInputIntent.Text -> previous.edit(intent.field, intent.value)
            is BrowseDraftInputIntent.Watch -> previous.copy(watch = intent.choice)
        }
        selection = selection.copy(draft = inputs.parse(selection.draft).query ?: selection.draft, inputs = inputs)
    }, onApply = { record(mapOf("editor_callback" to JsonPrimitive("authored-apply-no-server-query"))); open = false },
        onCancel = { record(mapOf("editor_callback" to JsonPrimitive("authored-cancel"))); open = false },
        onClearFilters = { selection = selection.copy(draft = selection.draft.copy(genres = emptyList(), yearRange = null,
            ratingRange = null, resolutionRange = null, watchStatus = null, search = null), inputs = null) })
    val content: @Composable () -> Unit = {
        val density = LocalDensity.current
        val safe = WindowInsets.safeDrawing
        val ime = WindowInsets.ime
        val nav = WindowInsets.navigationBars
        val safeBottom = safe.getBottom(density)
        val navigationBottom = nav.getBottom(density)
        val imeBottom = ime.getBottom(density)
        SideEffect { record(mapOf("dialog_measurement" to JsonPrimitive(if (legacy) "legacy" else "window"),
            "dialog_safe_bottom_px" to JsonPrimitive(safeBottom),
            "dialog_navigation_bottom_px" to JsonPrimitive(navigationBottom),
            "dialog_ime_bottom_px" to JsonPrimitive(imeBottom))) }
        SelectedBackgroundHost(enabled = true, modifier = Modifier.onGloballyPositioned { coordinates ->
            val position = coordinates.positionInWindow()
            record(mapOf("dialog_content_bounds_px" to JsonArray(listOf(position.x.toInt(), position.y.toInt(),
                coordinates.size.width, coordinates.size.height).map(::JsonPrimitive))))
        }) {
            com.ferrex.android.ui.library.PhoneBrowseQueryEditor(state, callbacks)
        }
    }
    if (legacy) androidx.compose.ui.window.Dialog(onDismissRequest = callbacks.onCancel,
        properties = androidx.compose.ui.window.DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false), content = content)
    else com.ferrex.android.ui.home.PhoneBrowseEditorDialog(onDismissRequest = callbacks.onCancel, content = content)
}

private const val MOVIE_LIBRARY = "636f6c6c-6c69-7000-8000-000000000001"
private const val SERIES_LIBRARY = "636f6c6c-6c69-7000-8000-000000000002"
private data class AuthoredPhoneSample(val slug: String, val card: LibraryMediaCard, val presentation: BrowseMediaPresentation?, val poster: String, val backdrop: String)

@Composable
private fun AuthoredPhoneLeaves(scene: String, initialLayout: String, samples: List<AuthoredPhoneSample>, resolutions: Map<ImageRequestKey, ImageResolution>, imageLoader: ImageLoader, homeActionsMode: AuthoredHomeActionMode, onAction: (String) -> Unit, longContinueTitle: Boolean = false, continueCaptionCase: AuthoredContinueCaptionCase = AuthoredContinueCaptionCase.Existing,
    layoutOverride: PhoneLibraryViewMode? = null, shellPanels: PhoneBrowsePanels? = null) {
    val session = remember { com.ferrex.android.ui.qa.FerrexVisualQaFixtures.signedInSession("https://phone-leaf-preview.invalid",
        CurrentUser("636f6c6c-7361-7000-8000-000000000999", "authored-leaf"), online = true, loginGeneration = null) }
    val scope = remember { ServerCacheScope.from(session.serverUrl, session.user.id) }
    val connection = session.connectionRecoveryUi()
    val cards = remember(samples) { samples.map { it.card }.sortedBy { it.title } }
    val presentation = remember(samples) { samples.associate { it.card.stableKey to it.presentation } }
    val freshness = LibraryFreshness.Fresh(cards.size, 0L)
    when (scene) {
        "home" -> {
            val home = remember(samples, homeActionsMode, longContinueTitle, continueCaptionCase) {
                authoredPhoneHomeState(samples.associate { it.slug to it.card }, homeActionsMode, longContinueTitle, continueCaptionCase)
            }
            val actions = authoredPhoneHomeActions(home, homeActionsMode, onAction)
            HomeDestinationContent(rememberLazyListState(), PaddingValues(), session, connection, null, freshness, home,
                resolutions, true, imageLoader, scope, { onAction("retry-home") }, { row, item -> onAction("home-legacy-details:$row:$item") },
                { onAction("libraries") }, { onAction("search") }, { onAction("account") }, { onAction("retry-connection") }, { onAction("diagnostics") },
                actions = actions)
        }
        "browse" -> {
            var layout by remember { mutableStateOf(if (initialLayout == "wide") PhoneLibraryViewMode.Wide else PhoneLibraryViewMode.Posters) }
            val movies = LibraryInfo(MOVIE_LIBRARY, "Authored Movies", LibraryKind.Movies)
            val series = LibraryInfo(SERIES_LIBRARY, "Authored Series", LibraryKind.Series)
            val seriesCards = remember { listOf("1883", "A.P. Bio", "Arcane", "Bones", "Castle", "Community").map { title ->
                val id = UUID.nameUUIDFromBytes("authored-series:$title".toByteArray()).toString()
                LibraryMediaCard("series:$SERIES_LIBRARY:$id", title, "Series", "Authored Series", MediaRouteArgs(BrowseMediaType.Series, id, SERIES_LIBRARY, BrowseSourceSurface.LibraryGrid), null, null, null)
            } }
            // Explicit authored order fixture only: this bypasses no production owner and proves no admission.
            val query = LibraryBrowseQuery()
            val server = UUID.nameUUIDFromBytes("authored-server".toByteArray()).toString()
            val binding = LibraryIndexBinding(com.ferrex.android.navigation.RouteRestoreBinding(
                com.ferrex.android.navigation.RouteRestoreIdentity(session.serverUrl, session.user.id, "authored-leaf", server),
                session.sessionKey, "authored-no-authority", 1, setOf(movies.id)), 1, 1)
            val capabilities = LibraryIndexCapabilities(1, true, true, listOf("title"), listOf("media_type"), 100000)
            val fixture = ResolvedLibraryQueryIndex(binding, movies, query, capabilities,
                LibraryIndexStamp(session.user.id, server, 1, 1, 1, 1), cards.map {
                    LibraryCatalogEntry(com.ferrex.android.core.collections.CollectionMediaId("movie", it.route.mediaId), movies.id)
                }, LibraryPartitionCount(cards.size, cards.size), 1)
            val queryPresentation = com.ferrex.android.ui.library.PhoneBrowseQueryPresentation(
                LibraryBrowseControlsState(library = movies, capabilities = capabilities, order = fixture), fixture) { onAction("sort/filter") }
            LibraryDestinationContent(contentPadding = PaddingValues(), connectionStatus = connection, selectedTab = HomeLibraryTab.Movies,
                movieLibraries = emptyList(), seriesLibraries = emptyList(), movieLibraryInfos = listOf(movies), seriesLibraryInfos = listOf(series),
                selectedMovieLibraryId = movies.id, selectedSeriesLibraryId = series.id, onSelectedMovieLibrary = { onAction("movie-library:$it") }, onSelectedSeriesLibrary = { onAction("series-library:$it") },
                selectedMovieInfo = movies, selectedSeriesInfo = series,
                indexedMovieCards = IndexedMovieCards(cards, 0, 0), selectedSeriesCards = seriesCards, browseQuery = queryPresentation, imageResolutions = resolutions, imageLoaderAvailable = true, imageLoader = imageLoader, scope = scope,
                gridState = rememberLazyGridState(), freshness = freshness, selectedLibraryId = movies.id, onSelect = { onAction("details:${it.stableKey}") }, onSyncSelected = { onAction("sync") },
                onClearSelected = { onAction("clear") }, onChangeServer = { onAction("change-server") }, onResetConnection = { onAction("reset") }, onOpenDiagnostics = { onAction("diagnostics") },
                layout = layoutOverride ?: layout, onLayout = { layout = it }, presentationFor = { presentation[it.stableKey] }, onPlay = { onAction("play:${it.stableKey}") },
                shellPanels = shellPanels)
        }
        else -> LazyColumn(contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            item("heading") { PhoneCatalogSectionHeading("Movies") }
            items(cards, key = { it.stableKey }) { card ->
                FerrexMobileWideMediaCard(title = card.title, presentation = presentation[card.stableKey], subtitle = card.subtitle,
                    poster = MediaArtObject.forCategory(BrowseImageCategory.Poster, request = card.imageKey?.let { MediaArtRequest(it) }, fallbackLabel = "No poster"),
                    backdrop = MediaArtObject.forCategory(BrowseImageCategory.Backdrop, request = card.backdropKey?.let { MediaArtRequest(it) }, fallbackLabel = "No backdrop"),
                    posterResolution = card.imageKey?.let(resolutions::get), backdropResolution = card.backdropKey?.let(resolutions::get), imageLoader = imageLoader, serverUrl = session.serverUrl,
                    onDetails = { onAction("details:${card.stableKey}") }, onPlay = { onAction("play:${card.stableKey}") }, testTag = "authored-wide-${card.stableKey}")
            }
        }
    }
}
