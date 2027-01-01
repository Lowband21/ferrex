package com.ferrex.android.ui.connections

import android.app.Application
import android.view.KeyEvent.KEYCODE_BACK
import android.view.KeyEvent.KEYCODE_DPAD_CENTER
import android.view.KeyEvent.KEYCODE_DPAD_DOWN
import android.view.KeyEvent.KEYCODE_DPAD_LEFT
import android.view.KeyEvent.KEYCODE_DPAD_RIGHT
import android.view.KeyEvent.KEYCODE_DPAD_UP
import android.view.KeyEvent.KEYCODE_MENU
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import com.ferrex.android.core.collections.CollectionSaveController
import com.ferrex.android.core.connection.SaveServer
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.search.*
import com.ferrex.android.core.watch.WatchMediaProgress
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.android.tv.ui.TvCollectionsScreen
import com.ferrex.android.tv.ui.TvMediaDetailScreen
import com.ferrex.android.tv.ui.TvNavigationShell
import com.ferrex.android.tv.ui.TvSidebarBack
import com.ferrex.android.tv.ui.TvUiScaled
import com.ferrex.android.tv.ui.detail.TvCouchPage
import com.ferrex.android.tv.ui.foundation.LocalTvFocusAllowed
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import kotlinx.coroutines.CompletableDeferred
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
internal class TvConnectionsTest : ConnectionsScreenFixture() {
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun inlinePostersOwnMenuDirectionsAndTheReturnToTheSelectedCredit() {
        val library = CreditLibrary()
        val start = library.at
        library.detailOnTv().use { screen ->
            fun checkFocus(title: String) = assertTrue("Expected $title, found " + screen.focused(), title in screen.focused().orEmpty())
            screen.picture("design-tv-inline-open")
            assertEquals(0, library.titleReads)
            assertFalse(screen.visible("Unverified from TMDB"))
            assertFalse(screen.visible("Menu · Connections"))
            assertTrue(screen.visible("Also directed by"))
            screen.press(KEYCODE_DPAD_DOWN)
            screen.picture("design-tv-inline-credit")
            checkFocus("Fantastic Mr. Fox")
            screen.press(KEYCODE_DPAD_DOWN, KEYCODE_DPAD_RIGHT, KEYCODE_DPAD_RIGHT)
            screen.picture("design-tv-inline-cast")
            checkFocus("Willem Dafoe")
            screen.press(KEYCODE_DPAD_CENTER)
            screen.picture("design-tv-inline-person")
            checkFocus("Fantastic Mr. Fox")
            assertTrue(screen.visible("Also featuring"))
            screen.press(KEYCODE_DPAD_UP)
            checkFocus("Willem Dafoe")
            screen.press(KEYCODE_DPAD_DOWN)
            checkFocus("Fantastic Mr. Fox")
            screen.press(KEYCODE_DPAD_LEFT)
            checkFocus("About")
            assertFalse(library.requests.any { it["view"] == JsonPrimitive("profile") })
            screen.press(KEYCODE_DPAD_CENTER)
            screen.picture("design-tv-inline-about")
            assertEquals(JsonPrimitive("profile"), library.requests.last()["view"])
            assertTrue(screen.visible("July 22, 1955 (age 71)"))
            screen.press(KEYCODE_BACK)
            checkFocus("About")
            screen.press(KEYCODE_DPAD_RIGHT)
            checkFocus("Fantastic Mr. Fox")
            screen.press(KEYCODE_DPAD_RIGHT)
            checkFocus("The Lighthouse")
            screen.picture("design-tv-inline-right")
            screen.press(KEYCODE_MENU)
            assertFalse(library.active.visible)
            screen.picture("design-tv-inline-hold")
            screen.press(KEYCODE_DPAD_UP, KEYCODE_DPAD_DOWN, KEYCODE_BACK)
            checkFocus("The Lighthouse")
            screen.press(KEYCODE_MENU, KEYCODE_DPAD_LEFT)
            checkFocus("Fantastic Mr. Fox")
            assertFalse(screen.nodes().any {
                "Connections for The Lighthouse" in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
            })
            screen.press(KEYCODE_MENU)
            screen.picture("design-tv-inline-fox-menu")
            screen.press(KEYCODE_DPAD_CENTER)
            screen.picture("design-tv-inline-explore")
            assertTrue(library.active.visible)
            assertNotEquals(library.active.source, library.active.trail?.root)
            screen.press(KEYCODE_BACK)
            checkFocus("Fantastic Mr. Fox")
            screen.press(KEYCODE_DPAD_CENTER)
            screen.picture("design-tv-inline-next")
            assertNotEquals(start, library.at)
            screen.press(KEYCODE_DPAD_LEFT)
            checkFocus("Back to The Grand Budapest Hotel")
            screen.press(KEYCODE_DPAD_CENTER)
            assertEquals(start, library.at)
            screen.picture("design-tv-inline-back")
            checkFocus("Fantastic Mr. Fox")
            assertEquals(13L, library.active.detailChoice?.person)
            screen.press(KEYCODE_DPAD_RIGHT, KEYCODE_DPAD_RIGHT, KEYCODE_DPAD_CENTER)
            screen.picture("design-tv-inline-clear")
            assertTrue(screen.visible("Wes Anderson"))
            assertTrue(library.saves.isEmpty())
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun theNinthSlotReachesTheGridAndBackReturnsToSeeAll() {
        val library = CreditLibrary().apply { paged = true }
        fun focus(label: String, actual: String?) = assertTrue("Expected $label, found $actual", label in actual.orEmpty())
        library.detailOnTv().use { screen ->
            screen.press(KEYCODE_DPAD_DOWN, KEYCODE_DPAD_DOWN, KEYCODE_DPAD_RIGHT, KEYCODE_DPAD_RIGHT, KEYCODE_DPAD_CENTER)
            focus("Arrival", screen.focused())
            repeat(8) { screen.press(KEYCODE_DPAD_RIGHT) }
            screen.picture("catalog-tv-end")
            fun slot(tag: String) = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == tag }
            val end = slot("tv-credit-see-all")
            for (index in 6..7) {
                val cover = slot("tv-credit-film-$index")
                assertEquals("Poster and still align with the same end card", end.size, cover.size)
                assertEquals(end.boundsInRoot.top, cover.boundsInRoot.top, 1f)
            }
            focus("See all credits for Willem Dafoe", screen.focused())
            screen.press(KEYCODE_DPAD_CENTER)
            screen.picture("catalog-tv-grid")
            focus("Arrival", screen.focused())
            screen.press(KEYCODE_DPAD_RIGHT)
            focus("Blade Runner", screen.focused())
            screen.press(KEYCODE_DPAD_CENTER)
            assertEquals("Blade Runner 2049", library.currentTitle)
            screen.press(KEYCODE_DPAD_LEFT, KEYCODE_DPAD_CENTER)
            focus("Blade Runner", screen.focused())
            screen.press(KEYCODE_DPAD_DOWN)
            focus("Chapter 1", screen.focused())
            screen.press(KEYCODE_DPAD_DOWN, KEYCODE_DPAD_RIGHT)
            focus("Chapter 8", screen.focused())
            screen.press(KEYCODE_DPAD_RIGHT)
            focus("The Fall", screen.focused())
            screen.press(KEYCODE_DPAD_CENTER)
            assertEquals("The Fall", library.currentTitle)
            screen.press(KEYCODE_DPAD_LEFT, KEYCODE_DPAD_CENTER)
            focus("The Fall", screen.focused())
            screen.picture("catalog-tv-last")
            screen.press(KEYCODE_BACK)
            screen.picture("catalog-tv-return")
            focus("See all credits for Willem Dafoe", screen.focused())
            screen.press(KEYCODE_DPAD_LEFT)
            focus("Chapter 1", screen.focused())
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun theGridKeepsTheLargerTwoRowTvScale() {
        val library = CreditLibrary().apply { paged = true }
        library.screen { art, details, movie, back ->
            TvCreditPage(art, details, movie, back, rows = 2)
        }.use { screen ->
            screen.press(KEYCODE_DPAD_DOWN, KEYCODE_DPAD_DOWN, KEYCODE_DPAD_RIGHT, KEYCODE_DPAD_RIGHT, KEYCODE_DPAD_CENTER)
            repeat(8) { screen.press(KEYCODE_DPAD_RIGHT) }
            screen.picture("catalog-tv-large-end")
            assertTrue("See all" in screen.focused().orEmpty())
            screen.press(KEYCODE_DPAD_CENTER)
            screen.picture("catalog-tv-large-grid")
            assertTrue("Arrival" in screen.focused().orEmpty())
            assertTrue(screen.visible("Cast"))
            val first = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == "grid-credit-0" }
            val grid = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == "credit-grid" }
            // Four columns at two rows, six at the default density.
            assertTrue("Keep the TV scale in the dialog", first.size.width > grid.size.width / 5)
            screen.press(KEYCODE_BACK)
            assertTrue("See all" in screen.focused().orEmpty())
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun duplicateCreditsFollowTheChosenJobAndItsRowOnReturn() {
        val library = CreditLibrary().apply { duplicate = true }
        library.detailOnTv().use { screen ->
            screen.press(KEYCODE_DPAD_DOWN, KEYCODE_DPAD_DOWN, KEYCODE_DPAD_DOWN, KEYCODE_DPAD_RIGHT)
            assertTrue(screen.focused().orEmpty().contains("Producer"))
            screen.press(KEYCODE_DPAD_CENTER)
            assertTrue(screen.focused().orEmpty().contains("Fantastic Mr. Fox"))
            val chosen = requireNotNull(library.active.detailChoice?.portrait)
            assertEquals(13L, chosen.person)
            assertEquals(1, chosen.index)
            screen.press(KEYCODE_DPAD_LEFT, KEYCODE_DPAD_CENTER)
            assertTrue(screen.visible("Producer in The Grand Budapest Hotel"))
            screen.press(KEYCODE_BACK, KEYCODE_DPAD_RIGHT, KEYCODE_DPAD_CENTER)
            screen.press(KEYCODE_DPAD_LEFT, KEYCODE_DPAD_CENTER)
            assertEquals(chosen, library.active.detailChoice?.portrait)
            screen.press(KEYCODE_DPAD_UP)
            assertTrue(screen.focused().orEmpty().contains("Producer"))
            screen.press(KEYCODE_DPAD_UP, KEYCODE_DPAD_RIGHT, KEYCODE_DPAD_RIGHT)
            assertTrue(screen.focused().orEmpty().contains("Jopling"))
            screen.press(KEYCODE_DPAD_CENTER)
            val cast = requireNotNull(library.active.detailChoice?.portrait)
            assertEquals(chosen.person, cast.person)
            assertNotEquals(chosen.rail, cast.rail)
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun pressingOkAgainBeforeTheFilmIsVisibleReversesTheDrawer() {
        val library = CreditLibrary()
        val start = library.at
        library.detailOnTv().use { screen ->
            screen.press(KEYCODE_DPAD_DOWN, KEYCODE_DPAD_DOWN, KEYCODE_DPAD_RIGHT, KEYCODE_DPAD_RIGHT)
            screen.pressOnce(KEYCODE_DPAD_CENTER)
            screen.advanceFrames(13)
            assertTrue(screen.focused().orEmpty().contains("Willem Dafoe"))
            screen.pressOnce(KEYCODE_DPAD_CENTER)
            screen.advanceFrames(4)
            assertEquals(start, library.at)
            assertNull(library.active.detailChoice?.person)
            val reads = library.requests.size
            screen.press(KEYCODE_DPAD_CENTER)
            assertEquals(13L, library.active.detailChoice?.person)
            assertEquals(reads, library.requests.size)
            assertTrue(screen.focused().orEmpty().contains("Fantastic Mr. Fox"))
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun aMoveDuringTheRevealOutranksAutomaticFilmFocus() {
        CreditLibrary().detailOnTv().use { screen ->
            screen.press(KEYCODE_DPAD_DOWN, KEYCODE_DPAD_DOWN, KEYCODE_DPAD_RIGHT, KEYCODE_DPAD_RIGHT)
            screen.pressOnce(KEYCODE_DPAD_CENTER)
            screen.advanceFrames(13)
            screen.press(KEYCODE_DPAD_LEFT)
            assertTrue(screen.focused().orEmpty().contains("Tony Revolori"))
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun theRemoteCanLeaveTheOpeningDrawerAndItsReceivingPortraitCanCloseIt() {
        val library = CreditLibrary()
        library.detailOnTv().use { screen ->
            fun height() = screen.nodes().single {
                it.config.getOrNull(SemanticsProperties.TestTag) == "credit-drawer"
            }.size.height
            screen.press(KEYCODE_DPAD_DOWN, KEYCODE_DPAD_DOWN, KEYCODE_DPAD_RIGHT, KEYCODE_DPAD_RIGHT)
            fun portrait() = screen.nodes().single {
                it.config.getOrNull(SemanticsProperties.TestTag) == "tv-person:2"
            }
            val portraitSize = portrait().size
            assertFalse(portrait().config[SemanticsProperties.Selected])
            screen.picture("drawer-tv-closed")
            screen.pressOnce(KEYCODE_DPAD_CENTER)
            screen.advanceFrames(13)
            val part = height()
            screen.picture("drawer-tv-opening")
            assertTrue(screen.focused().orEmpty().contains("Willem Dafoe"))
            screen.settle()
            val full = height()
            assertTrue("opened through $part of $full", part in 1 until full)
            assertTrue(screen.focused().orEmpty().contains("Fantastic Mr. Fox"))
            // Focus moved to the film. The portrait still identifies its drawer.
            assertEquals(portraitSize, portrait().size)
            assertTrue(portrait().config[SemanticsProperties.Selected])
            screen.picture("drawer-tv-open")
            screen.press(KEYCODE_DPAD_UP)
            assertTrue(screen.focused().orEmpty().contains("Willem Dafoe"))
            screen.pressOnce(KEYCODE_DPAD_CENTER)
            screen.advanceFrames(6)
            screen.picture("drawer-tv-closing")
            assertFalse(portrait().config[SemanticsProperties.Selected])
            assertTrue(height() in 1 until full)
            screen.settle()
            assertTrue(screen.visible("Also directed by"))
        }
    }

    private fun CreditLibrary.detailOnTv(watchReady: Boolean = true) = screen { art, details, movie, back ->
        TvCreditPage(art, details, movie, back, caller = caller, watchReady = watchReady)
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun browsingTheCastTakesPrecedenceOverALateReply() {
        val library = CreditLibrary()
        library.detailOnTv(watchReady = false).use { screen ->
            assertFalse(screen.visible("Retry watch state"))
            assertTrue(screen.says("tv-sidebar:issues").orEmpty().startsWith("Review issues (1)"))
            val before = screen.focused()
            screen.tap("tv-sidebar:issues")
            assertEquals("Dismiss", screen.focused())
            assertTrue(screen.visible("Retry watch state"))
            screen.press(KEYCODE_BACK)
            assertEquals(before, screen.focused())
            screen.picture("design-tv-overlay-recovery")
            screen.press(KEYCODE_DPAD_DOWN, KEYCODE_DPAD_DOWN, KEYCODE_DPAD_RIGHT, KEYCODE_DPAD_RIGHT)
            assertTrue("Willem Dafoe" in screen.focused().orEmpty())
            val held = CompletableDeferred<Unit>()
            library.pending = held
            screen.press(KEYCODE_DPAD_CENTER, KEYCODE_DPAD_LEFT)
            val previous = screen.focused()
            assertTrue("Tony Revolori" in previous.orEmpty())
            val stop = screen.nodes().first { it.config.getOrNull(SemanticsProperties.Focused) == true }
            assertNull(stop.config.getOrNull(SemanticsActions.OnClick))
            library.pending = null
            held.complete(Unit)
            screen.settle()
            assertTrue(screen.visible("Also featuring"))
            assertEquals(previous, screen.focused())
        }
    }

    private fun collection() = show(true, shelf = { art ->
        art.HomeBackground {
            TvUiScaled(3) {
                val jobs = rememberCoroutineScope()
                val controller = remember { CollectionSaveController(SaveServer(), jobs) }
                val collection = remember { shelfState(art) }
                val back = remember { FocusRequester() }
                CompositionLocalProvider(LocalTvFocusAllowed provides !entry.visible) {
                    TvNavigationShell("collections", "After dark", enabled = true, modalVisible = entry.visible,
                        headerFocus = remember { FocusRequester() }, onDestination = {}, onDiagnostics = {},
                        back = TvSidebarBack("Back to Collections", back) {}, onConnections = entry::open) { inset ->
                        TvCollectionsScreen(collection, controller, art.images, art.loader, entry.scope,
                            remember { TvFocusRestorer("night") }, rememberLazyGridState(), { _, _ -> },
                            { error("Member opened") }, {}, { member -> art.cards.find { it.route.mediaId == member.mediaId.id } },
                            contentPadding = inset, showHeader = false, wide = false, onConnections = entry::open)
                    }
                }
            }
        }
    })

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun exploreTheCollectionFromTheViewControlsAndReturnToTheSameAction() {
        collection().use { screen ->
            screen.picture("design-tv-collection")
            assertTrue("Label the action beside Posters", screen.visible("Connections"))
            val path = mutableListOf(screen.focused())
            screen.press(KEYCODE_DPAD_UP)
            repeat(2) {
                path.add(screen.focused())
                if ("Connections" !in screen.focused().orEmpty()) screen.press(KEYCODE_DPAD_RIGHT)
            }
            screen.picture("design-tv-collection-focus")
            assertEquals(0, reads)
            assertTrue("Collection focus: $path, ${screen.focused()}", "Connections" in screen.focused().orEmpty())
            screen.press(KEYCODE_DPAD_CENTER)
            screen.picture("design-tv-patterns")
            assertEquals(connectionOrigin(null, shelfId)?.get("source"), requests.single()["source"])
            assertNull(entry.trail!!.current.cover)
            assertTrue(screen.visible("Denis Villeneuve · Director"))
            screen.press(KEYCODE_BACK)
            screen.picture("design-tv-collection-back")
            assertNull(entry.trail)
            assertTrue("Returned to ${screen.focused()}", "Connections" in screen.focused().orEmpty())
            assertEquals(1, reads)
            assertEquals(0, writes)
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun theCollectionSidebarStillOpensTheWholeShelf() {
        collection().use { screen ->
            screen.press(KEYCODE_DPAD_LEFT)
            repeat(14) {
                if ("Connections" !in screen.focused().orEmpty()) screen.press(KEYCODE_DPAD_DOWN)
            }
            screen.picture("design-tv-collection-sidebar")
            assertTrue("Connections" in screen.focused().orEmpty())
            screen.press(KEYCODE_DPAD_CENTER)
            assertEquals(connectionOrigin(null, shelfId)?.get("source"), requests.single()["source"])
            screen.press(KEYCODE_BACK)
            assertNull(entry.trail)
            assertTrue("Connections" in screen.focused().orEmpty())
            assertEquals(0, writes)
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun televisionShowsAFullTitlePage() {
        show(true, cinema = true).use { screen ->
            screen.picture("design-tv")
            assertTrue(screen.visible("Dune"))
            screen.select("Turn over, Blade Runner 2049")
            screen.picture("design-tv-reverse")
            assertTrue(screen.focused().orEmpty().contains("Start from Blade Runner 2049"))
            assertTrue(screen.visible("Start from Blade Runner 2049"))
            val title = screen.nodes().single { node ->
                node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == "Blade Runner 2049" }
            }
            assertTrue("Leave room for the cover above the film title", title.boundsInRoot.top > screen.height / 3f)
            screen.press(KEYCODE_BACK)
            assertTrue(screen.focused().orEmpty().contains("Blade Runner 2049"))
            assertEquals(1, reads)
            assertEquals(0, writes)
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun remoteChoosesAnotherGroupAndReturnsToItsPosterWithoutAnotherRead() {
        show(true, cinema = true).use { screen ->
            assertTrue(screen.focused().orEmpty().contains("Details, Arrival"))
            screen.press(KEYCODE_DPAD_LEFT)
            repeat(6) {
                if ("Alien world" !in screen.focused().orEmpty()) screen.press(KEYCODE_DPAD_DOWN)
            }
            assertTrue(screen.focused().orEmpty().contains("Alien world"))
            screen.press(KEYCODE_DPAD_CENTER)
            screen.picture("design-tv-group")
            assertTrue(screen.focused().orEmpty().contains("Details, Annihilation"))
            assertFalse(screen.visible("Arrival"))
            screen.press(KEYCODE_DPAD_RIGHT, KEYCODE_DPAD_CENTER)
            assertTrue(screen.focused().orEmpty().contains("Start from Annihilation"))
            screen.press(KEYCODE_BACK)
            assertTrue(screen.focused().orEmpty().contains("Turn over, Annihilation"))
            assertEquals(1, reads)
            assertEquals(0, writes)
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun exploringMakesTheSelectedFilmTheStartingPointAndBackRestoresItsControl() {
        show(true, cinema = true).use { screen ->
            screen.select("Turn over, Arrival")
            screen.press(KEYCODE_DPAD_CENTER)
            screen.picture("design-tv-explore")
            assertTrue(screen.visible("Arrival"))
            val current = requireNotNull(entry.trail).current
            assertEquals("00000000-0000-4000-8000-000000000010", current.cover?.iid)
            assertTrue(requireNotNull(current.cover) in entry.images)
            assertEquals(2, reads)
            screen.select("Back")
            assertTrue(screen.visible("Dune"))
            assertNull(entry.trail?.current?.cover)
            assertTrue(screen.focused().orEmpty().contains("Turn over, Arrival"))
            assertEquals(3, reads)
            assertEquals(0, writes)
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun traceKeepsBothRolesAndOnlyChangesTheRequestedExclusion() {
        show(true, cinema = true, path = true).use { screen ->
            screen.select("Amy Adams · Any role")
            assertTrue(screen.visible("Credit role"))
            screen.select("Cast")
            val roles = buildJsonObject { put("first_role", "Cast"); put("second_role", "Director") }
            assertEquals(roles, requests.last()["filters"])
            screen.picture("design-tv-path")
            assertTrue(screen.visible("Amy Adams · Cast"))
            assertTrue(screen.visible("Denis Villeneuve · Director"))
            screen.select("Find a path without this")
            assertEquals(1, requests.last()["omit"]!!.jsonArray.size)
            assertEquals(roles, requests.last()["filters"])
            assertFalse(screen.visible("Arrival"))
            screen.select("Restore skipped links")
            assertFalse(requests.last().containsKey("omit"))
            assertEquals(roles, requests.last()["filters"])
            assertTrue(screen.visible("Arrival"))
            assertEquals(0, writes)
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun aCachedHomeBackdropWaitsForTheCurrentAnswer() {
        val gate = CompletableDeferred<Unit>()
        pending = gate
        failRead = true
        show(true, cinema = true, fromPoster = true).use { screen ->
            assertNotNull(entry.trail?.current?.backdrop)
            assertTrue(screen.visible("Checking your library…"))
            assertTrue(entry.images.isEmpty())
            screen.picture("design-tv-loading")
            gate.complete(Unit)
            screen.settle()
            assertTrue(screen.visible("Refresh"))
            assertTrue(entry.images.isEmpty())
            assertFalse(screen.visible("Blade Runner 2049"))
            screen.picture("design-tv-error")
            failRead = false
            screen.select("Refresh")
            assertTrue(requireNotNull(entry.trail?.current?.backdrop) in entry.images)
            assertTrue(screen.visible("Blade Runner 2049"))
            assertEquals(2, reads)
            assertEquals(0, writes)
        }
    }

    @Test
    @Config(qualifiers = "w640dp-h360dp-land-xxhdpi")
    fun enlargedSystemTextKeepsTheSingleColumnNavigable() {
        show(true, cinema = true, narrow = true, fromPoster = true).use { screen ->
            assertEquals("Back", screen.focused())
            val turn = "Turn over, Blade Runner 2049"
            repeat(10) {
                if (turn !in screen.focused().orEmpty()) screen.press(KEYCODE_DPAD_DOWN)
            }
            screen.picture("design-tv-large-type")
            assertTrue(screen.focused().orEmpty().contains(turn))
            screen.press(KEYCODE_DPAD_CENTER)
            screen.picture("design-tv-large-type-turn")
            assertTrue(screen.focused().orEmpty().contains("Start from Blade Runner 2049"))
            assertTrue(screen.visible("Start from Blade Runner 2049"))
            screen.press(KEYCODE_BACK)
            assertTrue(screen.focused().orEmpty().contains(turn))
            assertTrue(screen.visible("Turn over"))
            assertEquals(1, reads)
            assertEquals(0, writes)
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun aFilmOpenedFromAMatchNamesTheWayBackEvenAfterAnotherSearch() {
        show(true, cinema = true, fromPoster = true) { art, details, movie, back ->
            TvCreditPage(art, details, movie, back, details.callerLabel(entry.frame) ?: "Home")
        }.use { screen ->
            assertTrue(screen.focused().orEmpty().contains("Details, Blade Runner 2049"))
            screen.press(KEYCODE_DPAD_CENTER)
            screen.picture("design-tv-title")
            assertTrue(screen.visible("Blade Runner 2049"))
            assertTrue(screen.says("tv-credit-film-0").orEmpty().contains("Arrival"))
            screen.press(KEYCODE_MENU)
            screen.picture("design-tv-title-credits")
            assertTrue(screen.focused().orEmpty().contains("Details, Arrival"))
            assertEquals(connectionOrigin(opened.single(), null)?.get("source"), requests.last()["source"])
            screen.press(KEYCODE_BACK, KEYCODE_DPAD_LEFT)
            screen.picture("design-tv-title-back")
            assertTrue(screen.focused().orEmpty().contains("Back to Connections"))
            screen.press(KEYCODE_DPAD_CENTER)
            screen.picture("design-tv-title-return")
            assertTrue(screen.focused().orEmpty().contains("Details, Blade Runner 2049"))
            assertEquals(4, reads)
            assertEquals(requests.first(), requests.last())
            assertEquals(0, writes)
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun theTelevisionUsesOnlyTheStartingFilmsArt() {
        show(true, cinema = true, fromPoster = true).use { screen ->
            screen.picture("design-tv-arrival")
            val start = entry.trail!!
            assertTrue(requireNotNull(start.current.backdrop) in entry.images)
            screen.select("Turn over, Blade Runner 2049")
            screen.picture("design-tv-arrival-reverse")
            screen.press(KEYCODE_DPAD_CENTER)
            assertNull(entry.trail!!.current.backdrop)
            assertEquals("00000000-0000-4000-8000-000000000011", entry.trail!!.current.cover?.iid)
            screen.picture("design-tv-direct")
            assertTrue(screen.focused().orEmpty().contains("Details, Arrival"))
            screen.press(KEYCODE_BACK)
            screen.picture("design-tv-direct-back")
            assertTrue(screen.focused().orEmpty().contains("Turn over, Blade Runner 2049"))
            assertEquals(start.current.backdrop, entry.trail!!.current.backdrop)
            assertEquals(0, writes)
        }
    }
}


@Composable
internal fun TvCreditPage(
    art: ConnectionPosters,
    details: ConnectionEntry,
    movie: DetailLoadResult.Movie,
    back: () -> Unit,
    caller: String = "Home",
    watchReady: Boolean = true,
    rows: Int = 3,
) {
    val id = movie.detail.id
    val watch = if (watchReady) WatchRepositoryState(media = mapOf(id to WatchMediaProgress(id)))
        else WatchRepositoryState()
    TvUiScaled(rows) {
        val sidebar = remember { FocusRequester() }
        TvNavigationShell("home", "Home", enabled = true, modalVisible = details.visible,
            headerFocus = remember { FocusRequester() }, onDestination = {}, onDiagnostics = {},
            back = TvSidebarBack("Back to $caller", sidebar, back), visit = details.frame) {
            CompositionLocalProvider(LocalTvFocusAllowed provides !details.visible) {
                TvMediaDetailScreen(movie, watch, LibraryFreshness.Fresh(26, 0L),
                    art.images, art.loader, details.scope, null, art.health, onBack = back,
                    onRetryConnection = {}, onRetryCacheSync = {}, onClearSelectedCache = {}, onClearAllCache = {},
                    onChangeServer = {}, onResetConnection = {}, onRetryWatch = {}, onClearProgress = {},
                    onMarkMovieWatched = { _, _ -> }, onMarkEpisodeWatched = { _, _ -> }, onMarkSeriesWatched = { _, _ -> },
                    onPlaybackContract = { error("Unexpected Play") }, onOpenDetail = { error("Unexpected title") },
                    onOpenDiagnostics = {}, onSave = { error("Unexpected Save") }, onConnections = details::open,
                    onLeaveToSidebar = { sidebar.requestFocus() }, retainedCouch = remember { TvCouchPage() })
            }
        }
        ConnectionDialog(details, true, art.images, art.loader, movie) { error("Unexpected Details") }
    }
}
