package com.ferrex.android.tv.ui

import com.ferrex.android.ui.library.LibraryCursor

import android.app.Application
import android.view.KeyEvent.KEYCODE_BACK
import android.view.KeyEvent.KEYCODE_DPAD_CENTER
import android.view.KeyEvent.KEYCODE_DPAD_DOWN
import android.view.KeyEvent.KEYCODE_DPAD_LEFT
import android.view.KeyEvent.KEYCODE_DPAD_RIGHT
import android.view.KeyEvent.KEYCODE_DPAD_UP
import android.view.KeyEvent.KEYCODE_MENU
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseSortField
import com.ferrex.android.core.browse.BrowseMediaPresentation
import com.ferrex.android.core.browse.BrowseVideoFacts
import com.ferrex.connectivity.CatalogCardSort
import com.ferrex.connectivity.CatalogSort
import com.ferrex.android.core.browse.BrowseSortGroup
import com.ferrex.android.core.browse.LibraryGroups
import com.ferrex.android.core.browse.BrowseViewMode
import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.*
import com.ferrex.android.tv.ui.foundation.RememberTvFocusEntry
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.tv.ui.foundation.cancelTvFocusEntryOnNavigation
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.connections.ConnectionDialog
import com.ferrex.android.ui.connections.ConnectionEntry
import com.ferrex.android.ui.connections.ConnectionPosters
import com.ferrex.android.ui.connections.DetailCreditHost
import com.ferrex.android.ui.connections.LocalDetailCreditHost
import com.ferrex.android.ui.connections.TvCreditPage
import com.ferrex.android.ui.theme.FerrexTheme
import com.ferrex.android.ui.theme.ModernBrowseTheme
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w960dp-h540dp-land-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class TvPosterConnectionsTest {
    @Test
    fun contextualCaptionsOnAShortGridRemainReadableWithoutTheGroupControl() {
        val library = "00000000-0000-4000-8000-000000000002"
        val scope = verifiedTestScope("https://fixture.invalid", "00000000-0000-4000-8000-000000000001", listOf(library))
        val posters = ConnectionPosters(library)
        val cards = posters.cards.mapIndexed { i, card ->
            card.copy(cardSort = CatalogCardSort(CatalogSort.FILE_SIZE, 6_250_000_000 - 870_000_000L * i))
        }
        for (mode in BrowseViewMode.entries) {
            val focus = TvFocusRestorer("browse")
            val grid = LazyGridState()
            RenderedScreen {
                FerrexTheme {
                    RememberTvFocusEntry(focus)
                    Box(Modifier.fillMaxSize().background(ModernBrowseTheme.Canvas).padding(22.dp)) {
                        TvBrowseMediaGrid(cards, mode, posters.images, posters.loader,
                            scope, focus, grid, true, onSelect = { error("Opened Details") },
                            presentation = { BrowseMediaPresentation(
                                year = it.subtitle, runtimeMinutes = 116,
                                video = BrowseVideoFacts(ratingTenths = 84, contentRating = "PG-13",
                                    resolution = 1080, bitrate = 7_310_000, fileSize = 5_640_000_000)) },
                            onPlay = { error("Played media") }, playable = { true }, playLabel = { "Play" })
                    }
                }
            }.use { screen ->
                val lines = screen.nodes().flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }
                screen.picture("facts-tv-$mode")
                assertTrue(lines.toString(), lines.any { it.startsWith("6.25 GB") })
                assertFalse(lines.any { "5.64 GB" in it })
                if (mode == BrowseViewMode.Wide) assertTrue(lines.toString(), lines.any { "1080p" in it })
                val measured = screen.textLayouts().filter { it.layoutInput.text.text.startsWith("6.25 GB") }
                assertTrue(measured.isNotEmpty())
                assertFalse(measured.any { it.isLineEllipsized(0) })
            }
        }
    }

    @Test
    fun cursorComesAfterPlayAndDetailsAndReturnsToTheFirstTitle() {
        val library = "00000000-0000-4000-8000-000000000002"
        val scope = verifiedTestScope("https://fixture.invalid", "00000000-0000-4000-8000-000000000001", listOf(library))
        val posters = ConnectionPosters(library)
        val cards = posters.libraryCards.sortedBy { it.title.removePrefix("The ") }
        val starts = cards.mapIndexed { i, card ->
            BrowseSortGroup(i, card.title.removePrefix("The ").take(1))
        }.distinctBy { it.label }
        val groups = requireNotNull(LibraryGroups.create(BrowseSortField.Title, starts, cards.size))
        val cursor = LibraryCursor(groups)
        val focus = TvFocusRestorer("browse")
        val grid = LazyGridState()
        RenderedScreen {
            FerrexTheme {
                RememberTvFocusEntry(focus)
                Box(Modifier.fillMaxSize().background(ModernBrowseTheme.Canvas).padding(22.dp)) {
                    TvBrowseMediaGrid(cards, BrowseViewMode.Wide, posters.images, posters.loader,
                        scope, focus, grid, true, onSelect = { error("Opened Details") }, presentation = { null },
                        onPlay = { error("Played media") }, playable = { true }, playLabel = { "Play" }, cursor = cursor)
                }
            }
        }.use { screen ->
            assertTrue(screen.focused().orEmpty().startsWith("Play Annihilation"))
            screen.press(KEYCODE_DPAD_RIGHT)
            assertTrue(screen.focused().orEmpty().startsWith("Details for Annihilation"))
            assertFalse(cursor.remote)
            assertFalse(cursor.expanded)
            assertEquals(0, cursor.activity)
            screen.picture("cursor-tv-grid")
            repeat(10) { if (!cursor.remote) screen.press(KEYCODE_DPAD_RIGHT) }
            assertTrue(cursor.remote)
            assertTrue(cursor.expanded)
            // F spans two rows. Go past it and back so the remote must
            // restore the first member, whose displayed title starts with The.
            screen.press(KEYCODE_DPAD_DOWN)
            assertEquals("G", groups.label(cursor.active))
            screen.press(KEYCODE_DPAD_UP)
            assertEquals("F", groups.label(cursor.active))
            assertEquals(listOf("The Fall", "Fantastic Mr. Fox"), groups.members(cursor.active).map { cards[it].title })
            screen.picture("cursor-tv-wide")
            // Repeats can arrive before the preceding scroll request is laid out.
            screen.pressOnce(KEYCODE_DPAD_DOWN)
            screen.pressOnce(KEYCODE_DPAD_UP)
            screen.press(KEYCODE_DPAD_LEFT)
            assertFalse(cursor.remote)
            assertFalse(cursor.expanded)
            val focused = screen.nodes().single { it.config.getOrNull(SemanticsProperties.Focused) == true }
            assertEquals(listOf("Details for The Fall"), focused.config[SemanticsProperties.ContentDescription])
        }
    }

    @Test
    fun wideBrowseCanTurnOverPlayAndReturnToTheSamePlayTarget() {
        val library = "00000000-0000-4000-8000-000000000002"
        val scope = verifiedTestScope("https://fixture.invalid", "00000000-0000-4000-8000-000000000001", listOf(library))
        val posters = ConnectionPosters(library)
        val focus = TvFocusRestorer("browse")
        val grid = LazyGridState()
        val played = mutableListOf<LibraryMediaCard>()
        val details = mutableListOf<LibraryMediaCard>()
        val connections = mutableListOf<LibraryMediaCard>()
        RenderedScreen {
            FerrexTheme {
                RememberTvFocusEntry(focus)
                Box(Modifier.fillMaxSize().background(ModernBrowseTheme.Canvas).padding(22.dp)) {
                    TvBrowseMediaGrid(posters.cards, BrowseViewMode.Wide, posters.images, posters.loader,
                        scope, focus, grid, true, onSelect = { details.add(it) }, presentation = { null },
                        onPlay = { played.add(it) }, playable = { true }, playLabel = { "Play" },
                        onConnections = { connections.add(it) })
                }
            }
        }.use { screen ->
            val play = screen.focused()
            assertTrue(play.orEmpty().startsWith("Play Arrival"))
            screen.picture("design-browse-tv")
            screen.hold(KEYCODE_DPAD_CENTER)
            assertTrue(screen.visible("Connections"))
            screen.picture("design-browse-tv-turn")
            assertTrue("Wide Browse must name the film", screen.visible("Arrival"))
            assertTrue(screen.chosen("Connections for Arrival"))
            screen.press(KEYCODE_DPAD_UP)
            assertTrue(screen.chosen("Details for Arrival"))
            screen.press(KEYCODE_DPAD_CENTER)
            assertEquals(posters.cards.first(), details.single())
            assertEquals(play, screen.focused())
            screen.press(KEYCODE_MENU, KEYCODE_DPAD_UP, KEYCODE_BACK)
            assertFalse(screen.visible("Connections"))
            assertEquals(play, screen.focused())
            assertTrue(played.isEmpty() && connections.isEmpty())
            screen.press(KEYCODE_MENU, KEYCODE_DPAD_CENTER)
            assertEquals(posters.cards.first(), connections.single())
            assertTrue(played.isEmpty())
            assertEquals(play, screen.focused())
            screen.press(KEYCODE_DPAD_CENTER)
            assertEquals(posters.cards.first(), played.single())
        }
    }

    private fun RenderedScreen.chosen(description: String): Boolean = nodes().any { node ->
        node.config.getOrNull(SemanticsProperties.Selected) == true &&
            description in node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
    }

    private fun RenderedScreen.showsReverse(title: String): Boolean =
        visible("Connections") && visible("Details") && nodes().any { node ->
            "Connections for $title" in node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
        }

    @Test
    fun okStillOpensDetailsAndBothMenuAndHoldCanTurnAPoster() {
        val library = "00000000-0000-4000-8000-000000000002"
        val scope = verifiedTestScope("https://fixture.invalid", "00000000-0000-4000-8000-000000000001", listOf(library))
        val posters = ConnectionPosters(library)
        val visit = TvHomeVisitRetention()
        val restorer = visit.focus
        val rows = mutableIntStateOf(TvUiScaleReferenceRows)
        val session = posters.session(scope)
        val details = mutableListOf<String>()
        val requests = mutableListOf<JsonObject>()
        val grant = requireNotNull(ContentAccessAuthority.snapshot(scope)).connectionAuthority()
        val reader = ConnectionReader(object : MediaSearchTransport {
            override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("Search")
            override suspend fun connections(scope: ServerCacheScope, request: JsonObject): ApiResult<ConnectionPage> {
                requests.add(request)
                return ApiResult.Success(posters.suggestions(request, grant))
            }
        })
        val visiting = mutableStateOf(false)
        val entry = ConnectionEntry(scope, reader, 1uL, null, mutableStateMapOf()) { !visiting.value }
        val actions = posters.actions(entry) { _, key ->
            details.add(key)
            visiting.value = true
        }
        RenderedScreen {
            FerrexTheme {
                if (visiting.value) {
                    val film = remember { posters.arrival(posters.cards.first().route) }
                    val page = remember {
                        ConnectionEntry(scope, reader, 2uL, connectionOrigin(film.route, null), mutableStateMapOf()) { visiting.value }
                    }
                    val host = DetailCreditHost(page, { error("Unexpected film") })
                    CompositionLocalProvider(LocalDetailCreditHost provides host) {
                        TvCreditPage(posters, page, film, { visiting.value = false })
                    }
                    return@FerrexTheme
                }
                val header = remember { FocusRequester() }
                posters.HomeBackground {
                    TvUiScaled(rows.intValue) {
                        Box(Modifier.fillMaxSize().cancelTvFocusEntryOnNavigation(restorer)) {
                            TvNavigationShell("home", "Home", enabled = true, modalVisible = entry.visible, headerFocus = header,
                                onDestination = {}, onDiagnostics = {}, channelsEnabled = true, homeFocusRestorer = restorer) { padding ->
                                TvUnscaled {
                                    TvHomeContent(
                                        state = session, repositoryState = null, homeFeature = posters.home,
                                        movieLibraryInfos = emptyList(), seriesLibraryInfos = emptyList(),
                                        movieLibraries = emptyList(), seriesLibraries = emptyList(),
                                        selectedTab = HomeLibraryTab.Movies, onSelectedTab = {}, selectedMovieLibraryId = null,
                                        selectedSeriesLibraryId = null, selectedMovieInfo = null, selectedSeriesInfo = null,
                                        onSelectedMovieLibrary = {}, onSelectedSeriesLibrary = {}, imageResolutions = posters.images,
                                        imageLoader = posters.loader, scope = scope, focusRestorer = restorer, searchAvailable = true,
                                        playbackNotice = null, connectionStatus = posters.health, onRetryContinueWatching = {},
                                        onRetryConnection = {}, onOpenSearch = {}, onOpenGrid = {}, onOpenDetail = {},
                                        onRetryLibraries = {}, onSyncSelected = {}, onClearSelected = {}, onClearAll = {},
                                        onSignOut = {}, onChangeServer = {}, onResetConnection = {}, onOpenDiagnostics = {},
                                        contentPadding = padding, homeActions = actions, homeHeaderKeys = tvHomeHeaderKeys(true),
                                        scrollState = visit.scroll, railStates = visit.rails,
                                    )
                                }
                            }
                        }
                        ConnectionDialog(entry, true, posters.images, posters.loader) { error("Unexpected Details") }
                    }
                }
            }
        }.use { screen ->
            fun nextFilmLeft() = screen.nodes().filter { node ->
                node.config.getOrNull(SemanticsProperties.TestTag) != null &&
                    node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it.contains("Blade Runner 2049") }
            }.minBy { it.boundsInRoot.top }.boundsInRoot.left

            val neighbor = nextFilmLeft()
            screen.picture("design-home-tv")
            // Keep the action available to a screen reader without putting a
            // second, labelled overlay on the focused artwork.
            assertTrue(screen.nodes().any { node ->
                node.config.getOrNull(SemanticsActions.OnLongClick)?.label == "Details and Connections for Arrival"
            })
            assertFalse(screen.nodes().any { node ->
                "Hold OK for Connections" in node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
            })
            // The caption below the focused cover stays visible during the turn.
            val first = screen.nodes().filter { node ->
                node.config.getOrNull(SemanticsProperties.TestTag) != null &&
                    node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it.contains("Arrival") }
            }.minBy { it.boundsInRoot.top }.boundsInRoot
            fun captionPixels() = (first.left.toInt() + 4 until first.right.toInt() - 4 step 3).flatMap { x ->
                ((first.top + first.width * 1.5f).toInt() + 6 until first.bottom.toInt() - 3 step 2).map { y -> screen.pixel(x, y) }
            }
            val caption = captionPixels()
            assertTrue(caption.distinct().size > 2)
            screen.press(KEYCODE_DPAD_CENTER)
            assertEquals(posters.cards.first().stableKey, details.single())
            screen.picture("design-tv-arrival-page")
            assertTrue(screen.says("tv-credit-film-0").orEmpty().contains("Blade Runner 2049"))
            assertEquals(connectionOrigin(posters.cards.first().route, null)?.get("source"), requests.single()["source"])
            screen.press(KEYCODE_DPAD_LEFT, KEYCODE_DPAD_CENTER)
            assertFalse(visiting.value)
            assertTrue(screen.focused().orEmpty().contains("Arrival"))
            screen.picture("design-tv-after-details")
            requests.clear()
            screen.press(KEYCODE_MENU)
            screen.picture("design-home-tv-turn")
            assertTrue(screen.showsReverse("Arrival"))
            assertEquals(neighbor, nextFilmLeft(), 1f)
            assertTrue(screen.chosen("Connections for Arrival"))
            screen.press(KEYCODE_DPAD_UP)
            screen.picture("design-home-tv-details")
            assertTrue(screen.chosen("Details for Arrival"))
            assertTrue("The menu covered the caption", caption == captionPixels())
            screen.press(KEYCODE_DPAD_DOWN)
            assertTrue(screen.chosen("Connections for Arrival"))
            screen.press(KEYCODE_DPAD_RIGHT)
            assertFalse(screen.visible("Connections"))
            assertTrue(requests.isEmpty())
            val selected = requireNotNull(restorer.restorationState.lastTarget(restorer.screen))
            screen.hold(KEYCODE_DPAD_CENTER)
            assertTrue(screen.showsReverse("Blade Runner 2049"))
            screen.press(KEYCODE_DPAD_CENTER)
            screen.picture("design-tv-blade-runner")
            val origin = requireNotNull(connectionOrigin(posters.cards[1].route, null))
            assertEquals(origin["source"], requests.single()["source"])
            assertTrue(screen.visible("Denis Villeneuve"))
            assertTrue(screen.focused().orEmpty().contains("Details, Arrival"))
            screen.press(KEYCODE_BACK)
            assertFalse(entry.visible)
            assertEquals(1, details.size)
            assertEquals(selected, restorer.restorationState.lastTarget(restorer.screen))
            assertTrue(screen.focused().orEmpty().contains("Blade Runner 2049"))
            screen.picture("design-home-tv-return")

            // A large poster should not push either film off screen.
            rows.intValue = 2
            screen.press(KEYCODE_MENU, KEYCODE_DPAD_CENTER)
            screen.picture("design-tv-two-rows")
            assertTrue(screen.focused().orEmpty().contains("Details, Arrival"))
            assertTrue(screen.visible("Blade Runner 2049"))
            assertTrue(screen.visible("Arrival"))
            screen.press(KEYCODE_DPAD_LEFT)
            screen.picture("design-tv-two-rows-focused")
            assertTrue(screen.focused().orEmpty().contains("Following"))
            screen.press(KEYCODE_DPAD_RIGHT)
            assertTrue(screen.focused().orEmpty().contains("Details, Arrival"))
            assertTrue("Keep the starting film in view", screen.visible("Blade Runner 2049"))
            assertTrue("Keep the film in view", screen.visible("Arrival"))
            assertTrue("Keep the director in view", screen.visible("Denis Villeneuve"))
            screen.press(KEYCODE_DPAD_RIGHT, KEYCODE_DPAD_CENTER)
            screen.picture("design-tv-two-rows-turned")
            assertTrue("Keep the title above the revealed action", screen.visible("Arrival"))
            assertTrue(screen.focused().orEmpty().contains("Start from Arrival"))
            assertTrue(screen.visible("Start from Arrival"))
            screen.press(KEYCODE_BACK)
            assertTrue(screen.focused().orEmpty().contains("Turn over, Arrival"))
            screen.picture("design-tv-two-rows-restored")
            assertTrue("Restore the shared credit", screen.visible("Denis Villeneuve"))
            assertTrue(screen.visible("Blade Runner 2049"))
            assertTrue(screen.visible("Arrival"))
            screen.press(KEYCODE_BACK)
            assertFalse(entry.visible)
            assertEquals(2, requests.size)

            // A second connection stays reachable in the independent source column.
            screen.press(KEYCODE_DPAD_LEFT, KEYCODE_MENU, KEYCODE_DPAD_CENTER)
            screen.picture("design-tv-two-rows-options")
            assertTrue(screen.visible("Arrival"))
            assertTrue(screen.visible("First contact"))
            assertTrue(screen.focused().orEmpty().contains("Details, Blade Runner 2049"))
            screen.press(KEYCODE_DPAD_LEFT)
            assertTrue(screen.focused().orEmpty().contains("Denis Villeneuve"))
            screen.press(KEYCODE_DPAD_DOWN)
            screen.picture("design-tv-two-rows-choose")
            assertTrue(screen.focused().orEmpty().contains("First contact"))
            assertTrue("Keep both films visible while picking a connection", screen.visible("Arrival"))
            assertTrue(screen.visible("Blade Runner 2049"))
            screen.press(KEYCODE_DPAD_CENTER)
            screen.picture("design-tv-two-rows-subject")
            assertTrue(screen.focused().orEmpty().contains("Details, Annihilation"))
            assertTrue(screen.visible("Annihilation"))
            assertTrue("Keep the starting title after changing the connection", screen.visible("Arrival"))
            screen.press(KEYCODE_DPAD_LEFT)
            assertTrue(screen.focused().orEmpty().contains("First contact"))
            screen.press(KEYCODE_DPAD_RIGHT)
            assertTrue(screen.focused().orEmpty().contains("Details, Annihilation"))
            assertEquals(3, requests.size)
            assertEquals(1, details.size)
        }
    }
}
