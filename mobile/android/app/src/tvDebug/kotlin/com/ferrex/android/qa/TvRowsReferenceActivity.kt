package com.ferrex.android.qa

import android.os.Bundle
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.focus.FocusRequester
import com.ferrex.android.core.auth.connectionRecoveryUi
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.home.HomeFeatureCard
import com.ferrex.android.core.home.HomeFeatureRow
import com.ferrex.android.core.home.HomeFeatureState
import com.ferrex.android.core.home.HomePresentationActions
import com.ferrex.android.core.home.HomeRowDestination
import com.ferrex.android.core.home.HomeRowKind
import com.ferrex.android.core.home.HomeRowState
import com.ferrex.android.core.home.HomeStatus
import com.ferrex.android.core.tvfocus.TvHomeFocusPolicy
import com.ferrex.android.core.watch.ContinueWatchingCard
import com.ferrex.android.core.watch.ContinueWatchingProgressState
import com.ferrex.android.tv.ui.TvHomeContent
import com.ferrex.android.tv.ui.TvNavigationShell
import com.ferrex.android.tv.ui.foundation.rememberTvFocusRestorer
import com.ferrex.android.ui.qa.FerrexVisualQaFixtures
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import coil.ImageLoader
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.tv.ui.TvPosterEntry
import com.ferrex.android.tv.ui.TvRowDensity
import com.ferrex.android.tv.ui.review.TvFocusedLineAnchor
import com.ferrex.android.tv.ui.review.TvRowsReference
import com.ferrex.android.ui.theme.FerrexTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import java.io.File
import java.util.UUID

/**
 * Debug-only rows reference. Extras: `rows` (2..5), `scrolled` (past Continue Watching),
 * `focus_card` (index of the drawn focused card) and `anchor` (`header` or `card`). With
 * `mode` = `home` it instead renders the production Home (TvNavigationShell and TvHomeContent)
 * on the same fixture, so the two can be compared on the same display. Home-only extras show the
 * sections the fixture otherwise lacks: `offline` (connection banner), `notice` (playback notice
 * text), `status` (Home service status panel), `no_resume` (no Continue Watching), `resume_state`
 * (`empty` or `error` Continue Watching) and `empty_shelf` (first shelf unavailable, no items). Art comes
 * from the TV preview fixture in files/compact-tv-preview/fixture.json when it is present
 * (the format TvCompactQaActivity reads); otherwise cards show placeholders.
 */
class TvRowsReferenceActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val rows = intent.getIntExtra("rows", TvRowDensity.DefaultRows).coerceIn(TvRowDensity.Supported)
        val scrolled = intent.getBooleanExtra("scrolled", false)
        val focusCard = intent.getIntExtra("focus_card", 2).coerceIn(0, 23)
        val anchor = if (intent.getStringExtra("anchor") == "card") TvFocusedLineAnchor.AboveCard else TvFocusedLineAnchor.HeaderStart
        val home = intent.getStringExtra("mode") == "home"
        val variant = HomeVariant(
            offline = intent.getBooleanExtra("offline", false),
            notice = intent.getStringExtra("notice"),
            status = intent.getBooleanExtra("status", false),
            noResume = intent.getBooleanExtra("no_resume", false),
            resumeState = intent.getStringExtra("resume_state"),
            emptyShelf = intent.getBooleanExtra("empty_shelf", false),
        )
        val fixture = rowsReferenceFixture(File(filesDir, "compact-tv-preview"))
        val loader = ImageLoader.Builder(this).build()
        val scope = ServerCacheScope.from("https://compact-tv-preview.invalid", "rows-reference")
        setContent {
            FerrexTheme(tv = true) {
                ModernBrowseTypography {
                    if (home) ProductionHomeRows(fixture, loader, scope, variant)
                    else TvRowsReference(rows, fixture.posters, fixture.resumes, fixture.images, loader, scope,
                        scrolled = scrolled, focusedCard = focusCard, anchor = anchor)
                }
            }
        }
    }
}

private class RowsReferenceFixture(
    val posters: List<TvPosterEntry>,
    val resumes: List<TvPosterEntry>,
    val images: Map<ImageRequestKey, ImageResolution>,
    val home: HomeFeatureState,
)

private data class HomeVariant(val offline: Boolean, val notice: String?, val status: Boolean, val noResume: Boolean,
    val resumeState: String? = null, val emptyShelf: Boolean = false)

/** The production Home on the fixture: the real shell, viewport, rails and cards. */
@Composable
private fun ProductionHomeRows(fixture: RowsReferenceFixture, loader: ImageLoader, scope: ServerCacheScope, variant: HomeVariant) {
    val state = remember { FerrexVisualQaFixtures.signedInSession(online = !variant.offline) }
    val homeFeature = remember(variant) {
        var firstShelf = true
        val rows = fixture.home.rows.filter { !variant.noResume || it.kind != HomeRowKind.ContinueWatching }.map { row ->
            when {
                row.kind == HomeRowKind.ContinueWatching && variant.resumeState == "empty" ->
                    row.copy(state = HomeRowState.Empty, items = emptyList())
                row.kind == HomeRowKind.ContinueWatching && variant.resumeState == "error" ->
                    row.copy(state = HomeRowState.Unavailable, subtitle = "Continue Watching could not load.", items = emptyList())
                row.kind == HomeRowKind.Collection && variant.emptyShelf && firstShelf -> {
                    firstShelf = false
                    row.copy(state = HomeRowState.Unavailable, subtitle = "This collection could not load.", items = emptyList())
                }
                else -> row
            }
        }
        if (variant.status) fixture.home.copy(status = HomeStatus.Error, message = "Home could not refresh. Showing saved rows.", rows = rows)
        else fixture.home.copy(rows = rows)
    }
    // See all needs an open-row action and a collection destination; neither navigates here.
    val actions = remember { HomePresentationActions(onDetails = { _, _ -> }, onOpenRow = {}) }
    val focusRestorer = rememberTvFocusRestorer(TvHomeFocusPolicy.SCREEN_HOME)
    val header = remember { FocusRequester() }
    TvNavigationShell("home", "Home", enabled = true, modalVisible = false, headerFocus = header,
        onDestination = {}, onDiagnostics = {}, modernTypography = true, homeFocusRestorer = focusRestorer) {
        TvHomeContent(
            state = state, repositoryState = null, homeFeature = homeFeature, homeActions = actions,
            movieLibraryInfos = emptyList(), seriesLibraryInfos = emptyList(),
            movieLibraries = emptyList(), seriesLibraries = emptyList(),
            selectedTab = HomeLibraryTab.Movies, onSelectedTab = {},
            selectedMovieLibraryId = null, selectedSeriesLibraryId = null,
            selectedMovieInfo = null, selectedSeriesInfo = null,
            onSelectedMovieLibrary = {}, onSelectedSeriesLibrary = {},
            imageResolutions = fixture.images, imageLoader = loader, scope = scope,
            focusRestorer = focusRestorer, searchAvailable = false, playbackNotice = variant.notice,
            connectionStatus = state.connectionRecoveryUi(),
            onRetryContinueWatching = {}, onRetryConnection = {}, onOpenSearch = {}, onOpenGrid = {}, onOpenDetail = {},
            onRetryLibraries = {}, onSyncSelected = {}, onClearSelected = {}, onClearAll = {},
            onSignOut = {}, onChangeServer = {}, onResetConnection = {}, onOpenDiagnostics = {},
            onFocusHeader = { runCatching { header.requestFocus() }.isSuccess },
        )
    }
}

private fun rowsReferenceFixture(dir: File): RowsReferenceFixture {
    val file = File(dir, "fixture.json")
    val rows = if (file.isFile) {
        runCatching { Json.parseToJsonElement(file.readText()).jsonArray.map { it.jsonObject } }.getOrDefault(emptyList())
    } else emptyList()
    val images = mutableMapOf<ImageRequestKey, ImageResolution>()
    fun image(row: JsonObject, field: String, category: BrowseImageCategory): ImageRequestKey? {
        val path = row[field]?.jsonPrimitive?.contentOrNull ?: return null
        val art = File(dir, path).takeIf { it.isFile } ?: return null
        val id = UUID.nameUUIDFromBytes("${row["id"]?.jsonPrimitive?.contentOrNull}:$field".toByteArray()).toString()
        val key = ImageRequestKey(id, category)
        images[key] = ImageResolution.Ready(key, art.toURI().toString(), "rows-reference-$field")
        return key
    }
    fun text(row: JsonObject?, field: String) = row?.get(field)?.jsonPrimitive?.contentOrNull
    val count = maxOf(rows.size, 12)
    val posters = List(count) { index ->
        val row = rows.getOrNull(index)
        val year = text(row, "year") ?: "${1990 + index}"
        val runtime = text(row, "runtime_minutes") ?: "${92 + index * 3}"
        TvPosterEntry(
            stableKey = "rows-reference:poster:$index",
            title = text(row, "title") ?: "Reference title ${index + 1}",
            subtitle = "$year • $runtime min",
            tertiary = null,
            imageKey = row?.let { image(it, "poster", BrowseImageCategory.Poster) },
            publicFallbackPath = null,
            route = null,
        )
    }
    val resumes = List(count) { index ->
        val row = rows.getOrNull(index)
        TvPosterEntry(
            stableKey = "rows-reference:resume:$index",
            title = text(row, "title") ?: "Reference title ${index + 1}",
            subtitle = if (index % 2 == 0) "S${index % 4 + 1} • E${index + 3} · Episode title" else "${1990 + index} · ${92 + index * 3} min",
            tertiary = "${12 + index * 7}m left",
            imageKey = null,
            publicFallbackPath = null,
            route = null,
            backdropKey = row?.let { image(it, "backdrop", BrowseImageCategory.Backdrop) },
            playbackLabel = "Resume · ${12 + index * 7} min left",
            progressFraction = (0.15f + index * 0.07f) % 0.95f,
        )
    }
    fun route(index: Int) = MediaRouteArgs(BrowseMediaType.Movie, "rows-ref-$index", "rows-reference", BrowseSourceSurface.LibraryGrid)
    fun card(index: Int, resume: Boolean): HomeFeatureCard {
        val poster = posters[index % count]
        val back = resumes[index % count]
        val media = LibraryMediaCard("rows-reference:card:$index", poster.title, if (resume) back.subtitle else poster.subtitle,
            "Reference", route(index), poster.imageKey, null, null, backdropKey = back.backdropKey)
        val progress = ContinueWatchingCard(media.stableKey, media.title, media.subtitle, "",
            if (resume) back.progressFraction else null,
            if (resume) ContinueWatchingProgressState.InProgress else ContinueWatchingProgressState.Pending,
            poster.imageKey, route(index))
        return HomeFeatureCard(media, route(index), progress)
    }
    val shelves = listOf("Recently Added Movies", "Recently Added Series", "Unwatched", "Comfort Rewatches", "Award Winners")
    val rowsOfHome = listOf(HomeFeatureRow("continue_watching", "Continue Watching", "", HomeRowKind.ContinueWatching,
        HomeRowState.Ready, List(12) { card(it, resume = true) })) + shelves.mapIndexed { row, title ->
        HomeFeatureRow("rows-reference-$row", title, "Reference shelf", HomeRowKind.Collection, HomeRowState.Ready,
            List(24) { card(row * 11 + it, resume = false) }, HomeRowDestination.Collection("rows-reference-$row", title))
    }
    return RowsReferenceFixture(posters, resumes, images, HomeFeatureState(HomeStatus.Ready, "Home", "", rowsOfHome))
}
