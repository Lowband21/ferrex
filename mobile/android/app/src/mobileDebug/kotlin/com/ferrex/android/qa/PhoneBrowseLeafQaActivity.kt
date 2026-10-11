package com.ferrex.android.qa

import android.os.Bundle
import androidx.activity.ComponentActivity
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
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil.ImageLoader
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.appearance.SelectedBackgroundHost
import com.ferrex.android.core.auth.AuthenticatedConnectionSurface
import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.auth.connectionRecoveryUi
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.home.*
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.*
import com.ferrex.android.core.mediaart.MediaArtObject
import com.ferrex.android.core.mediaart.MediaArtRequest
import com.ferrex.android.core.watch.ContinueWatchingCard
import com.ferrex.android.core.watch.ContinueWatchingProgressState
import com.ferrex.android.ui.components.FerrexMobileWideMediaCard
import com.ferrex.android.ui.home.HomeDestinationContent
import com.ferrex.android.ui.home.LibraryDestinationContent
import com.ferrex.android.ui.home.MovieIndexUiState
import com.ferrex.android.ui.home.PhoneCatalogSectionHeading
import com.ferrex.android.ui.home.PhoneLibraryViewMode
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
        enableEdgeToEdge()
        val scene = intent.getStringExtra("scene") ?: "home"
        val variant = intent.getStringExtra("variant") ?: "normal"
        val layout = intent.getStringExtra("layout") ?: "posters"
        journal["boundary"] = JsonPrimitive("Authored leaf QA only; no authenticated journey, server data, admission, watch history or playback claim")
        journal["scene"] = JsonPrimitive(scene)
        journal["variant"] = JsonPrimitive(variant)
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
                        SideEffect {
                            journal["density"] = JsonPrimitive(density.density)
                            journal["font_scale"] = JsonPrimitive(density.fontScale)
                            journal["safe_insets_px"] = JsonArray(listOf(insets.getLeft(density, androidx.compose.ui.unit.LayoutDirection.Ltr), insets.getTop(density), insets.getRight(density, androidx.compose.ui.unit.LayoutDirection.Ltr), insets.getBottom(density)).map(::JsonPrimitive))
                            writeJournal()
                        }
                        var action by remember { mutableStateOf<String?>(null) }
                        val onAction: (String) -> Unit = {
                            journal["last_callback"] = JsonPrimitive(it)
                            writeJournal()
                            action = it
                        }
                        Column(Modifier.fillMaxSize().safeDrawingPadding().testTag("phone-leaf-qa").onGloballyPositioned {
                            journal["root_bounds_px"] = JsonArray(listOf(it.size.width, it.size.height).map(::JsonPrimitive))
                            writeJournal()
                        }) {
                            // Explicit QA labeling keeps these captures distinct from the production shell.
                            Row(Modifier.fillMaxWidth().height(48.dp).padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                                Text("Authored leaf QA · $scene", fontSize = 12.sp, color = ModernBrowseTheme.Muted)
                            }
                            Box(Modifier.weight(1f)) { AuthoredPhoneLeaves(scene, layout, samples, resolutions, imageLoader, onAction) }
                        }
                        action?.let { callback ->
                            AlertDialog(onDismissRequest = { action = null }, title = { Text("Authored callback") },
                                text = { Text("$callback\n\nCallback recorded. No authentication check, network action or playback occurred.") },
                                confirmButton = { TextButton(onClick = { action = null }) { Text("Return") } })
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

private const val MOVIE_LIBRARY = "636f6c6c-6c69-7000-8000-000000000001"
private const val SERIES_LIBRARY = "636f6c6c-6c69-7000-8000-000000000002"
private data class AuthoredPhoneSample(val slug: String, val card: LibraryMediaCard, val presentation: BrowseMediaPresentation?, val poster: String, val backdrop: String)

@Composable
private fun AuthoredPhoneLeaves(scene: String, initialLayout: String, samples: List<AuthoredPhoneSample>, resolutions: Map<ImageRequestKey, ImageResolution>, imageLoader: ImageLoader, onAction: (String) -> Unit) {
    val session = remember { SessionState.Authenticated("https://phone-leaf-preview.invalid", CurrentUser("636f6c6c-7361-7000-8000-000000000999", "authored-leaf"), false, sessionKey = "authored-leaf-only") }
    val scope = remember { ServerCacheScope.from(session.serverUrl, session.user.id) }
    val connection = session.connectionRecoveryUi(AuthenticatedConnectionSurface.Home)
    val cards = remember(samples) { samples.map { it.card }.sortedBy { it.title } }
    val presentation = remember(samples) { samples.associate { it.card.stableKey to it.presentation } }
    val freshness = LibraryFreshness.Fresh(cards.size, 0L)
    when (scene) {
        "home" -> {
            val home = remember(samples) {
                fun item(slug: String, progress: Float? = null, caption: String = ""): HomeFeatureCard {
                    val card = samples.first { it.slug == slug }.card
                    return HomeFeatureCard(card, card.route, ContinueWatchingCard(card.stableKey, card.title, card.subtitle,
                        caption, progress, ContinueWatchingProgressState.InProgress, card.imageKey, card.route))
                }
                HomeFeatureState(HomeStatus.Ready, "Home", "Authored source043", listOf(
                    HomeFeatureRow("authored-continue", "Continue watching", "Authored progress only", HomeRowKind.ContinueWatching, HomeRowState.Ready,
                        listOf(item("fantastic-mr-fox", .27f, "Resume · 23:18"), item("arrival", .35f, "Resume · 41:06"), item("spirited-away", .10f, "Resume · 12:40"))),
                    HomeFeatureRow("authored-strange", "Strange company", "", HomeRowKind.Collection, HomeRowState.Ready, listOf(item("lighthouse"), item("arrival"), item("annihilation"))),
                    HomeFeatureRow("authored-handmade", "Handmade worlds", "", HomeRowKind.Collection, HomeRowState.Ready, listOf(item("fantastic-mr-fox"), item("spirited-away"), item("grand-budapest-hotel"))),
                ))
            }
            HomeDestinationContent(rememberLazyListState(), PaddingValues(), session, connection, null, freshness, home,
                resolutions, true, imageLoader, scope, { onAction("retry-home") }, { row, item -> onAction("home:$row:$item") },
                { onAction("libraries") }, { onAction("search") }, { onAction("account") }, { onAction("retry-connection") }, { onAction("diagnostics") })
        }
        "browse" -> {
            var layout by remember { mutableStateOf(if (initialLayout == "wide") PhoneLibraryViewMode.Wide else PhoneLibraryViewMode.Posters) }
            val movies = LibraryInfo(MOVIE_LIBRARY, "Authored Movies", LibraryKind.Movies)
            val series = LibraryInfo(SERIES_LIBRARY, "Authored Series", LibraryKind.Series)
            val seriesCards = remember { listOf("1883", "A.P. Bio", "Arcane", "Bones", "Castle", "Community").map { title ->
                val id = UUID.nameUUIDFromBytes("authored-series:$title".toByteArray()).toString()
                LibraryMediaCard("series:$SERIES_LIBRARY:$id", title, "Series", "Authored Series", MediaRouteArgs(BrowseMediaType.Series, id, SERIES_LIBRARY, BrowseSourceSurface.LibraryGrid), null, null, null)
            } }
            LibraryDestinationContent(contentPadding = PaddingValues(), connectionStatus = connection, selectedTab = HomeLibraryTab.Movies,
                onSelectedTab = { onAction("scope:${it.name}") }, movieLibraries = emptyList(), seriesLibraries = emptyList(), movieLibraryInfos = listOf(movies), seriesLibraryInfos = listOf(series),
                selectedMovieLibraryId = movies.id, selectedSeriesLibraryId = series.id, onSelectedMovieLibrary = { onAction("movie-library:$it") }, onSelectedSeriesLibrary = { onAction("series-library:$it") },
                selectedMovieInfo = movies, selectedSeriesInfo = series, movieSort = MovieSortMode.TitleAsc, movieFilter = MovieFilterMode.All,
                onMovieSort = { onAction("sort:${it.name}") }, onMovieFilter = { onAction("filter:${it.name}") }, movieIndexState = MovieIndexUiState.Applied(cards.indices.toList(), MovieFilterMode.All, MovieSortMode.TitleAsc),
                indexedMovieCards = IndexedMovieCards(cards, 0, 0), selectedSeriesCards = seriesCards, imageResolutions = resolutions, imageLoaderAvailable = true, imageLoader = imageLoader, scope = scope,
                gridState = rememberLazyGridState(), freshness = freshness, selectedLibraryId = movies.id, onSelect = { onAction("details:${it.stableKey}") }, onSyncSelected = { onAction("sync") },
                onClearSelected = { onAction("clear") }, onChangeServer = { onAction("change-server") }, onResetConnection = { onAction("reset") }, onOpenDiagnostics = { onAction("diagnostics") },
                layout = layout, onLayout = { layout = it }, presentationFor = { presentation[it.stableKey] }, onPlay = { onAction("play:${it.stableKey}") })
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
