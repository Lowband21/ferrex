package com.ferrex.android.ui.connections

import android.app.Application
import android.view.KeyEvent.KEYCODE_BACK
import android.view.MotionEvent.*
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.browse.CollectionViewMode
import com.ferrex.android.core.browse.PhoneShellDestination
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.connection.SaveServer
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.search.*
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.collections.CollectionSaveDialog
import com.ferrex.android.ui.collections.PhoneCollectionsScreen
import com.ferrex.android.ui.home.AuthenticatedPhoneShell
import com.ferrex.android.ui.theme.ModernBrowseTheme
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
internal class PhoneConnectionsTest : ConnectionsScreenFixture() {
    private fun RenderedScreen.credit(name: String) = nodes().single { node ->
        node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it.startsWith(name) }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun creditGlassTransmitsTheStageAndKeepsItsContentOpaque() {
        fun sample(stage: Color) = RenderedScreen(1080, 2280, television = false) {
            Box(Modifier.fillMaxSize().background(stage).creditGlass(0.dp), contentAlignment = Alignment.Center) {
                Box(Modifier.size(40.dp).background(Color.White))
            }
        }.use { screen ->
            assertEquals(Color.White.toArgb(), screen.pixel(screen.width / 2, screen.height / 2))
            android.graphics.Color.green(screen.pixel(screen.width / 2, screen.height / 3))
        }
        val transmitted = sample(Color.White) - sample(Color.Black)
        assertTrue("transmitted $transmitted of 255", transmitted in 40..210)
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun aCreditDrawerTravelsInBothDirectionsAndReversesWithoutLosingItsPortrait() {
        val library = CreditLibrary()
        library.screen().use { screen ->
            screen.moveBy("phone-compact-detail", y = 918f)
            fun toggle() = requireNotNull(screen.credit("Willem Dafoe").config[SemanticsActions.OnClick].action).invoke()
            fun height() = screen.taggedItem("credit-drawer").size.height
            val portraitSize = screen.credit("Willem Dafoe").size
            screen.picture("drawer-android-closed")
            toggle()
            screen.advanceFrames(4)
            assertEquals(13L, library.active.detailChoice?.person)
            // The read starts with the tap, before the title band has gone away.
            assertEquals(JsonPrimitive(13), library.requests.last()["source"]!!.jsonObject["person"])
            screen.picture("drawer-android-handoff")
            screen.advanceFrames(9)
            val part = height()
            screen.picture("drawer-android-opening")
            screen.settle()
            val full = height()
            screen.picture("drawer-android-open")
            val selected = screen.credit("Willem Dafoe")
            assertEquals(portraitSize, selected.size)
            assertTrue(selected.config[SemanticsProperties.Selected])
            assertTrue("opened through $part of $full", part in 1 until full)
            toggle()
            screen.advanceFrames(6)
            val closing = height()
            screen.picture("drawer-android-closing")
            assertTrue("closed through $closing of $full", closing in 1 until full)
            assertNull(library.active.detailChoice?.person)
            assertNull(screen.says("credit-film-0"))
            val reads = library.requests.size
            toggle()
            screen.advanceFrames(4)
            assertTrue("resume from the visible edge", height() >= closing)
            screen.settle()
            assertEquals(full, height())
            assertEquals(reads, library.requests.size)
            assertTrue(screen.visible("Also featuring"))
            screen.tap("clear-credit")
            assertTrue(screen.visible("Also directed by"))
            assertEquals(1, library.titleReads)
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun disabledAnimationsSwapInTheFirstLayoutWithoutAnIntermediateDrawer() {
        val library = CreditLibrary()
        library.screen(motionScale = 0f).use { screen ->
            screen.moveBy("phone-compact-detail", y = 918f)
            fun toggle() = requireNotNull(screen.credit("Willem Dafoe").config[SemanticsActions.OnClick].action).invoke()
            fun height() = screen.taggedItem("credit-drawer").size.height
            val title = height()
            toggle()
            screen.advanceFrames(3)
            val person = height()
            assertTrue(screen.visible("Also featuring"))
            screen.settle()
            assertEquals(height(), person)
            toggle()
            screen.advanceFrames(3)
            assertEquals(title, height())
            assertTrue(screen.visible("Also directed by"))
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun changingCastDoesNotCloseTheRowOrReviveItsPreviousFilm() {
        val library = CreditLibrary()
        library.screen().use { screen ->
            screen.moveBy("phone-compact-detail", y = 918f)
            screen.chooseDafoe()
            val full = screen.taggedItem("credit-drawer").size.height
            val held = CompletableDeferred<Unit>()
            library.pending = held
            requireNotNull(screen.credit("Ralph Fiennes").config[SemanticsActions.OnClick].action).invoke()
            screen.advanceFrames(4)
            assertEquals(11L, library.active.detailChoice?.person)
            assertTrue(screen.visible("Finding other titles"))
            assertNull(screen.says("credit-film-0"))
            assertTrue(screen.taggedItem("credit-drawer").size.height > 0)
            held.complete(Unit)
            screen.settle()
            assertTrue(screen.visible("No other titles in your library."))
            assertTrue(screen.taggedItem("credit-drawer").size.height in 1 until full)
        }
    }

    private fun RenderedScreen.chooseDafoe() {
        val portrait = credit("Willem Dafoe")
        requireNotNull(portrait.config[SemanticsActions.OnClick].action).invoke()
        settle()
    }

    private fun RenderedScreen.taggedItem(tag: String) = nodes().single {
        it.config.getOrNull(SemanticsProperties.TestTag) == tag
    }

    private fun RenderedScreen.moveBy(tag: String, x: Float = 0f, y: Float = 0f) {
        requireNotNull(taggedItem(tag).config[SemanticsActions.ScrollBy].action).invoke(x, y)
        settle()
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun allCreditsReusesTheFirstPageRetriesAndReturnsToTheLaterFilm() {
        val library = CreditLibrary().apply { paged = true; failMore = true }
        val original = library.at
        library.screen().use { screen ->
            screen.moveBy("phone-compact-detail", y = 918f)
            screen.chooseDafoe()
            screen.moveBy("credit-films", x = 6000f)
            screen.picture("catalog-phone-end")
            val episode = screen.taggedItem("credit-film-7")
            val end = screen.taggedItem("credit-see-all")
            assertEquals(episode.size, end.size)
            assertEquals(episode.boundsInRoot.top, end.boundsInRoot.top, 1f)
            val reads = library.requests.size
            screen.tap("credit-see-all")
            screen.picture("catalog-phone-grid")
            assertEquals(reads, library.requests.size)
            assertTrue(screen.says("grid-credit-0").orEmpty().contains("Arrival"))
            assertFalse(screen.visible("The Grand Budapest Hotel"))
            screen.moveBy("credit-grid", y = 18000f)
            assertTrue(screen.visible("Couldn’t load more credits."))
            assertEquals(JsonPrimitive(1), library.requests.last()["page"])
            assertNotNull(library.requests.last()["expected"])
            library.failMore = false
            screen.tap("retry-grid")
            screen.moveBy("credit-grid", y = 4000f)
            assertTrue(screen.says("grid-credit-15").orEmpty().contains("The Fall"))
            assertNull(screen.says("grid-credit-16"))
            screen.tap("grid-credit-15")
            assertEquals("The Fall", library.currentTitle)
            library.failMore = true
            screen.tap("phone-detail-back")
            screen.settle()
            assertEquals(original, library.at)
            assertTrue(screen.visible("Couldn’t load more credits."))
            library.failMore = false
            screen.tap("retry-grid")
            assertTrue(screen.says("grid-credit-15").orEmpty().contains("The Fall"))
            fun stills() = library.active.detailImages.count { it.category == BrowseImageCategory.Episode }
            assertTrue(stills() >= 3)
            screen.picture("catalog-phone-return")
            screen.press(KEYCODE_BACK)
            assertTrue(screen.says("credit-see-all").orEmpty().contains("Willem Dafoe"))
            assertEquals(1, stills())
            screen.tap("credit-see-all")
            val open = screen.taggedItem("grid-credit-0").config[SemanticsActions.OnClick].action
            library.allowed = false
            screen.settle()
            open?.invoke()
            screen.settle()
            assertEquals(original, library.at)
            assertNull(screen.says("grid-credit-0"))
        }
    }

    @Test
    @Config(qualifiers = "w720dp-h360dp-land-xxhdpi")
    fun aShortCreditRowStillReachesTheGridInLandscape() {
        CreditLibrary().apply { paged = true }.screen(landscape = true).use { screen ->
            screen.checkCreditGrid("wide")
        }
    }

    @Test
    @Config(qualifiers = "w320dp-h640dp-port-xxhdpi")
    fun largeTextStillLeavesRoomForTheCreditAndTheWayBack() {
        CreditLibrary().apply { paged = true }.screen(narrow = true).use { screen ->
            screen.checkCreditGrid("large")
        }
    }

    private fun RenderedScreen.checkCreditGrid(format: String) {
        taggedItem("phone-compact-detail").config[SemanticsActions.ScrollToIndex].action!!.invoke(4)
        settle()
        if (format == "large") {
            // At large type only two profiles fit. Scroll the cast itself
            // before looking for the third profile in the lazy row.
            val cast = generateSequence(credit("Ralph Fiennes")) { it.parent }
                .first { it.config.getOrNull(SemanticsProperties.HorizontalScrollAxisRange) != null }
            requireNotNull(cast.config[SemanticsActions.ScrollToIndex].action).invoke(2)
            settle()
        }
        chooseDafoe()
        moveBy("credit-films", x = 12000f)
        picture("catalog-phone-$format-end")
        tap("credit-see-all")
        assertTrue(visible("Credits in your library"))
        val label = says("grid-credit-0").orEmpty()
        assertTrue(label, "Arrival" in label && "Cast" in label)
        picture("catalog-phone-$format-grid")
        assertTrue("Keep the first role readable", visible("Cast"))
        if (format == "large") {
            val first = taggedItem("grid-credit-0").boundsInRoot
            val column = taggedItem("credit-grid").boundsInRoot
            // Two default-size covers (132 dp) fit in this window. At the
            // caller's 1.6x type scale the first film gets a column to itself.
            assertTrue("Large text needs a single column", first.width > column.width * .6f)
            assertTrue(first.bottom <= column.bottom && visible("Done"))
        }
        tap("close-credit-grid")
        assertTrue(says("credit-see-all").orEmpty().contains("Willem Dafoe"))
    }

    @Test
    fun onlyUnfilteredAdjacentPagesForTheSamePersonCanExtendTheDrawer() {
        val root = buildJsonObject {
            put("source", buildJsonObject { put("person", 42L) })
            put("page", 1)
        }
        fun next(request: JsonObject) = ConnectionGroup("credits", "Credits", "", emptyList(),
            listOf(ConnectionAction("Any words", request))).batch(emptyList(), 42L, 0).next
        assertEquals(1, next(root))
        for ((key, value) in listOf(
            "page" to JsonPrimitive(2), "source" to buildJsonObject { put("person", 33L) },
            "view" to JsonPrimitive("profile"), "topic" to JsonPrimitive("cast:1"),
            "filters" to buildJsonObject { put("first_role", "Actor") },
            "filters" to buildJsonObject { put("hide_watched", true) },
        )) assertNull(next(JsonObject(root + (key to value))))
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun aReasonAndItsFilmAreDifferentDestinationsWithOneTitleRead() {
        val library = CreditLibrary().apply { suggestions = 5 }
        val owner = library.at
        library.screen().use { screen ->
            screen.moveBy("phone-compact-detail", y = 8000f)
            assertEquals("Cast in both · Willem Dafoe", screen.says("related-reason-0"))
            screen.picture("related-android-posters")
            screen.moveBy("phone-compact-detail", y = -8000f)
            screen.moveBy("phone-compact-detail", y = 920f)
            screen.chooseDafoe()
            screen.moveBy("phone-compact-detail", y = 8000f)
            assertTrue(screen.visible("More like this"))
            assertTrue(screen.says("related-film-0").orEmpty().contains("The Lighthouse"))
            assertTrue(screen.says("related-film-1").orEmpty().contains("The Fall"))
            assertTrue(screen.says("related-film-0").orEmpty().contains("2019 · 109 min"))
            assertEquals("Cast in both · Willem Dafoe", screen.says("related-reason-0"))
            assertEquals("Story within a story", screen.says("related-reason-1"))
            assertEquals(1, library.titleReads)
            val before = screen.taggedItem("related-film-0").boundsInRoot
            val reason = screen.taggedItem("related-reason-0").boundsInRoot
            assertEquals(before.top, screen.taggedItem("related-film-1").boundsInRoot.top, 1f)
            assertEquals(reason.top, screen.taggedItem("related-reason-1").boundsInRoot.top, 1f)
            assertTrue(reason.height >= 48 * 3)
            screen.tap("related-reason-0")
            assertEquals(library.active.source, library.active.trail?.owner)
            assertEquals(JsonPrimitive("cast:13"), library.requests.last()["topic"])
            assertTrue(library.active.visible)
            assertEquals(owner, library.at)
            screen.press(KEYCODE_BACK)
            assertFalse(library.active.visible)
            assertEquals(before, screen.taggedItem("related-film-0").boundsInRoot)
            assertEquals(1, library.titleReads)
            screen.moveBy("related-films", x = 590f)
            val tag = "related-film-2"
            val target = screen.taggedItem(tag).boundsInRoot
            assertTrue(screen.visible("Suggested by TMDB"))
            assertNull(screen.says("related-reason-2"))
            assertTrue(screen.says(tag).orEmpty().contains("Spirited Away"))
            screen.picture("related-android-provider")
            screen.tap(tag)
            assertEquals("Spirited Away", library.currentTitle)
            screen.tap("phone-detail-back")
            screen.settle()
            screen.picture("related-android-return")
            val after = screen.taggedItem(tag).boundsInRoot
            assertEquals(target.top, after.top, 1f)
            assertEquals(target.left, after.left, 1f)
            assertEquals(13L, library.active.detailChoice?.person)
            assertEquals(3, library.titleReads)
            val stale = requireNotNull(screen.taggedItem(tag).config[SemanticsActions.OnClick].action)
            screen.tap(tag)
            library.suggestions = 0
            screen.tap("phone-detail-back")
            screen.moveBy("phone-compact-detail", y = 8000f)
            stale.invoke()
            screen.settle()
            assertEquals(owner, library.at)
            assertFalse(screen.visible("More like this"))
            assertTrue(library.saves.isEmpty())
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun aLateTitleDoesNotReplaceTheSelectedPersonOrAddASecondRead() {
        val held = CompletableDeferred<Unit>()
        val library = CreditLibrary().apply { suggestions = 1; titleWait = held }
        library.screen().use { screen ->
            assertEquals(1, library.titleReads)
            assertFalse(screen.visible("More like this"))
            screen.chooseDafoe()
            held.complete(Unit)
            screen.settle()
            assertEquals(13L, library.active.detailChoice?.person)
            assertTrue(screen.visible("Also featuring"))
            screen.moveBy("phone-compact-detail", y = 8000f)
            assertTrue(screen.says("related-film-0").orEmpty().contains("The Lighthouse"))
            assertEquals(1, library.titleReads)
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun oneMatchHoldsItsPlaceThroughARealSlideThenOpensFromItsCaption() {
        val library = CreditLibrary().apply { suggestions = 1 }
        library.screen().use { screen ->
            screen.moveBy("phone-compact-detail", y = 8000f)
            screen.picture("related-android-single")
            assertTrue(screen.says("related-film-0").orEmpty().contains("The Lighthouse"))
            assertNull(screen.says("related-film-1"))
            val start = screen.taggedItem("related-film-0").boundsInRoot
            fun layout() = listOf("phone-related", "related-caption-0", "related-reason-0")
                .map { screen.taggedItem(it).boundsInRoot }
            val before = layout()
            screen.touch(ACTION_DOWN, start.center.x, start.center.y)
            screen.advanceFrames(3)
            assertEquals(start, screen.taggedItem("related-film-0").boundsInRoot)
            screen.advanceFrames(android.view.ViewConfiguration.getLongPressTimeout() / 16 + 28)
            // The reversed poster hides the front control during a gesture.
            // Measure the row and both neighboring controls while it is turned.
            assertNull(screen.says("related-film-0"))
            screen.touch(ACTION_MOVE, start.right + 50f, start.center.y)
            screen.settle()
            assertEquals(before, layout())
            screen.picture("related-android-hold")
            screen.touch(ACTION_UP, start.right + 50f, start.center.y)
            screen.settle()
            assertEquals(listOf("The Lighthouse"), library.saves)
            assertEquals(start, screen.taggedItem("related-film-0").boundsInRoot)
            assertEquals(before, layout())
            val label = screen.taggedItem("related-caption-0").boundsInRoot.center
            screen.touch(ACTION_DOWN, label.x, label.y)
            screen.advanceFrames(3)
            screen.touch(ACTION_UP, label.x, label.y)
            screen.settle()
            assertEquals("The Lighthouse", library.currentTitle)
        }
    }

    @Test
    @Config(qualifiers = "w720dp-h360dp-land-xxhdpi")
    fun landscapeKeepsTheSharedFactBesideItsOwnPoster() {
        val library = CreditLibrary().apply { suggestions = 5 }
        library.screen(landscape = true).use { screen ->
            screen.moveBy("phone-compact-detail", y = 8000f)
            screen.picture("related-android-wide")
            for (index in 0..1) {
                val poster = screen.taggedItem("related-film-$index")
                val fact = screen.taggedItem("related-reason-$index")
                assertTrue(fact.boundsInRoot.left >= poster.boundsInRoot.right)
                assertEquals(fact.size.height.toFloat(), fact.boundsInRoot.height, 1f)
                assertEquals(poster.size.height.toFloat(), poster.boundsInRoot.height, 1f)
            }
        }
    }

    @Test
    @Config(qualifiers = "w320dp-h640dp-port-xxhdpi")
    fun largeTypePreservesThePosterSlotButRevokingAccessRemovesBothActions() {
        val library = CreditLibrary().apply { suggestions = 2; missingCover = true }
        library.screen(narrow = true).use { screen ->
            screen.moveBy("phone-compact-detail", y = 8000f)
            // Read the section from its heading, even when the footer
            // below it can scroll the upper part of the poster out of view.
            val row = screen.taggedItem("phone-related")
            if (row.size.height > row.boundsInRoot.height) {
                screen.moveBy("phone-compact-detail", y = row.boundsInRoot.height - row.size.height - 6f)
            }
            assertTrue(screen.visible("More like this"))
            screen.picture("related-android-large")
            val owner = library.at
            val card = screen.taggedItem("related-film-0")
            val reason = screen.taggedItem("related-reason-0")
            assertTrue(card.size.height > card.size.width)
            assertEquals(card.size.height.toFloat(), card.boundsInRoot.height, 1f)
            assertTrue(reason.boundsInRoot.width > 320f)
            assertTrue(reason.boundsInRoot.height >= 48 * 3)
            val save = card.config[SemanticsActions.CustomActions].single { it.label == "Save to collection" }
            val action = requireNotNull(reason.config[SemanticsActions.OnClick].action)
            library.allowed = false
            screen.settle()
            save.action()
            action.invoke()
            screen.settle()
            assertFalse(library.active.visible)
            assertTrue(library.saves.isEmpty())
            assertEquals(owner, library.at)
            assertFalse(screen.visible("More like this"))
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun fromDirectorToCastAndBackThroughAnotherFilmsDetails() {
        val library = CreditLibrary()
        val original = library.at
        library.screen().use { screen ->
            screen.picture("design-phone-inline-open")
            assertTrue(screen.visible("Also directed by"))
            assertTrue(screen.visible("Wes Anderson"))
            assertNull(screen.says("phone-detail-connections"))
            assertNull(screen.credit("Tony Revolori").config.getOrNull(SemanticsActions.OnClick))
            assertEquals(1, library.requests.size)
            val list = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == "phone-compact-detail" }
            requireNotNull(list.config[SemanticsActions.ScrollBy].action).invoke(0f, 918f)
            screen.settle()
            screen.picture("design-phone-inline-credit")
            screen.chooseDafoe()
            screen.picture("design-phone-inline-person")
            assertEquals(JsonPrimitive(13), library.requests.last()["source"]!!.jsonObject["person"])
            assertTrue(screen.visible("Also featuring"))
            assertTrue(screen.says("credit-film-0").orEmpty().contains("Fantastic Mr. Fox"))
            assertTrue(screen.says("credit-film-1").orEmpty().contains("The Lighthouse"))
            assertNull(screen.says("credit-film-2"))
            fun bounds(index: Int) = screen.nodes().single {
                it.config.getOrNull(SemanticsProperties.TestTag) == "credit-film-$index"
            }
            // Layout bounds alone miss a clipped cover when coming back through the dialog.
            fun farEdge() = bounds(1).boundsInRoot.run {
                (2..16).map { screen.pixel(right.toInt() - 14, (top + height * it / 20).toInt()) }
            }
            val edge = farEdge()
            assertTrue(edge.distinct().size > 4)
            val card = bounds(0).boundsInRoot
            val portrait = screen.credit("Willem Dafoe")
            assertTrue(portrait.config[SemanticsProperties.Selected])
            assertTrue(portrait.boundsInRoot.bottom <= card.top)
            assertTrue(screen.visible("Age 71 · Appleton, Wisconsin"))
            assertFalse(library.requests.any { it["view"] == JsonPrimitive("profile") })
            screen.tap("person-about")
            screen.picture("design-phone-inline-about")
            assertEquals(JsonPrimitive("profile"), library.requests.last()["view"])
            assertTrue(screen.visible("Jopling in The Grand Budapest Hotel"))
            assertTrue(screen.visible("July 22, 1955 (age 71)"))
            screen.select("Done")
            assertEquals(card, bounds(0).boundsInRoot)
            assertEquals(edge, farEdge())
            screen.touch(ACTION_DOWN, card.center.x, card.center.y)
            screen.advanceFrames(android.view.ViewConfiguration.getLongPressTimeout() / 16 + 3)
            screen.touch(ACTION_MOVE, card.right + 44f, card.bottom - 52f)
            screen.settle()
            screen.picture("design-phone-inline-hold")
            screen.touch(ACTION_UP, card.right + 44f, card.bottom - 52f)
            screen.settle()
            assertTrue(library.active.visible)
            assertNotEquals(library.active.source, library.active.trail?.root)
            screen.picture("design-phone-inline-explore")
            screen.press(KEYCODE_BACK)
            assertFalse(library.active.visible)
            assertEquals(original, library.at)
            screen.tap("credit-film-0")
            screen.picture("design-phone-inline-next")
            assertNotEquals(original, library.at)
            screen.tap("phone-detail-back")
            screen.settle()
            screen.picture("design-phone-inline-back")
            assertEquals(card.top, bounds(0).boundsInRoot.top, 1f)
            val second = bounds(1)
            assertEquals(second.size.width.toFloat(), second.boundsInRoot.width, 1f)
            assertEquals(edge, farEdge())
            assertEquals(original, library.at)
            assertEquals(13L, library.active.detailChoice?.person)
            assertTrue(screen.visible("Willem Dafoe"))
            screen.tap("clear-credit")
            screen.picture("design-phone-inline-clear")
            assertTrue(screen.visible("Also directed by"))
            assertTrue(library.saves.isEmpty())
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun aSwipeComesBackToTheSameFilmAtTheSamePoint() {
        val library = CreditLibrary().apply { many = true }
        library.screen().use { screen ->
            fun item(tag: String) = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == tag }
            fun swipe(label: String, x: Float, y: Float) {
                requireNotNull(item(label).config[SemanticsActions.ScrollBy].action).invoke(x, y)
                screen.settle()
            }
            assertTrue(screen.visible("Possible theme"))
            swipe("phone-compact-detail", 0f, 246f)
            swipe("credit-films", 583f, 0f)
            val target = "credit-film-2"
            val before = item(target).boundsInRoot
            assertTrue(before.left > 120f)
            assertTrue(item(target).size.width - before.width < 1f)
            // A stale scroll layer can crop the rightmost poster even when
            // Compose reports the full width. Check the rendered edge too.
            fun edge() = item(target).boundsInRoot.run {
                (2..16).map { screen.pixel(right.toInt() - 14, (top + height * it / 20).toInt()) }
            }
            val colors = edge()
            assertTrue(colors.distinct().size > 4)
            screen.picture("design-phone-inline-swipe")
            screen.tap(target)
            screen.tap("phone-detail-back")
            val after = item(target).boundsInRoot
            assertEquals(before.left, after.left, 1f)
            assertEquals(before.top, after.top, 1f)
            screen.picture("design-phone-inline-swipe-return")
            assertEquals(colors, edge())
            assertEquals(3, library.requests.size)

            // A later scan leaves just one different recommendation.
            // The old card can neither open nor give it the old position.
            val owner = library.at
            val previous = requireNotNull(item(target).config[SemanticsActions.OnClick].action)
            screen.tap(target)
            library.many = false
            screen.tap("phone-detail-back")
            previous.invoke()
            screen.settle()
            assertEquals(owner, library.at)
            assertNull(screen.says(target))
            assertTrue(screen.says("credit-film-0").orEmpty().contains("Fantastic Mr. Fox"))
            assertTrue(library.saves.isEmpty())
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun aProfileThatLostItsIdentityCannotReceiveTheOldFilms() {
        val library = CreditLibrary()
        library.screen().use { screen ->
            val pending = CompletableDeferred<Unit>()
            library.pending = pending
            screen.chooseDafoe()
            assertEquals(13L, library.active.detailChoice?.person)
            library.pending = null
            library.linked = false
            screen.settle()
            pending.complete(Unit)
            screen.settle()
            assertNull(library.active.detailChoice?.person)
            assertTrue(screen.visible("Also directed by"))
            assertNull(screen.says("credit-film-1"))
            assertNull(screen.credit("Willem Dafoe").config.getOrNull(SemanticsActions.OnClick))
            requireNotNull(screen.credit("Ralph Fiennes").config[SemanticsActions.OnClick].action).invoke()
            screen.settle()
            assertEquals(11L, library.active.detailChoice?.person)
            assertEquals(JsonPrimitive(11), library.requests.last()["source"]!!.jsonObject["person"])
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun holdingTheSuggestionSavesOnlyTheChosenFilmAndChecksAccessOnRelease() {
        val library = CreditLibrary()
        library.screen().use { screen ->
            val owner = library.at
            val poster = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == "credit-film-0" }
            val oldAction = poster.config[SemanticsActions.CustomActions].single { it.label == "Save to collection" }
            val card = poster.boundsInRoot
            fun holdOverSave() {
                screen.touch(ACTION_DOWN, card.center.x, card.center.y)
                screen.advanceFrames(android.view.ViewConfiguration.getLongPressTimeout() / 16 + 3)
                screen.touch(ACTION_MOVE, card.right + 60f, card.center.y)
                screen.settle()
            }
            holdOverSave()
            assertTrue(library.saves.isEmpty())
            screen.touch(ACTION_UP, card.right + 60f, card.center.y)
            screen.settle()
            assertEquals(listOf("Fantastic Mr. Fox"), library.saves)
            holdOverSave()
            library.allowed = false
            screen.settle()
            screen.touch(ACTION_UP, card.right + 60f, card.center.y)
            oldAction.action()
            screen.settle()
            assertEquals(listOf("Fantastic Mr. Fox"), library.saves)
            assertEquals(owner, library.at)
            assertFalse(library.active.visible)
            assertNull(screen.says("credit-film-0"))
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun delayedPersonCanBeClearedAndRetryKeepsTheCredit() {
        val library = CreditLibrary()
        library.screen().use { screen ->
            val held = CompletableDeferred<Unit>()
            library.pending = held
            screen.chooseDafoe()
            screen.picture("design-phone-inline-loading")
            assertTrue(screen.visible("Finding other titles"))
            library.pending = null
            screen.tap("clear-credit")
            held.complete(Unit)
            screen.settle()
            assertTrue(screen.visible("Also directed by"))
            assertNull(screen.says("clear-credit"))
            library.failed = true
            screen.chooseDafoe()
            screen.picture("design-phone-inline-retry")
            assertTrue(screen.visible("Try again"))
            library.failed = false
            library.empty = true
            screen.tap("retry-credit")
            screen.picture("design-phone-inline-empty")
            assertTrue(screen.visible("No other titles in your library."))
            assertEquals(library.requests.last(), library.requests[library.requests.lastIndex - 1])
            library.failed = true
            screen.tap("person-about")
            assertTrue(screen.visible("Couldn’t load the profile."))
            library.failed = false
            screen.select("Try again")
            assertTrue(screen.visible("Biography"))
            screen.select("Done")
            assertTrue(screen.visible("No other titles in your library."))
            screen.tap("clear-credit")
            // The person had no matches. The original title still has its featured director.
            assertTrue(screen.visible("Also directed by"))
        }
    }

    @Test
    @Config(qualifiers = "w720dp-h360dp-land-xxhdpi")
    fun inLandscapeTheFilmNamesStayWithTheirPosters() {
        val library = CreditLibrary()
        library.screen(landscape = true).use { screen ->
            screen.picture("design-phone-inline-open-wide")
            val list = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == "phone-compact-detail" }
            requireNotNull(list.config[SemanticsActions.ScrollToIndex].action).invoke(4)
            screen.settle()
            screen.chooseDafoe()
            screen.picture("design-phone-inline-person-wide")
            assertTrue(screen.visible("Also featuring"))
            // Only the poster should announce the name and runtime. The
            // visible caption sits beside it without a duplicate focus stop.
            fun tagged(tag: String) = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == tag }
            listOf("Fantastic Mr. Fox" to "87 min", "The Lighthouse" to "109 min").forEachIndexed { index, (title, duration) ->
                val spoken = screen.says("credit-film-$index").orEmpty()
                assertTrue(spoken, title in spoken && duration in spoken)
                val poster = tagged("credit-film-$index").boundsInRoot
                val caption = tagged("credit-caption-$index")
                val box = caption.boundsInRoot
                assertTrue(box.left >= poster.right && box.center.y in poster.top..poster.bottom)
                assertEquals(caption.size.width.toFloat(), box.width, 1f)
                assertEquals(caption.size.height.toFloat(), box.height, 1f)
            }
            fun edge() = tagged("credit-caption-1").boundsInRoot.run {
                val bounds = tagged("credit-film-1").boundsInRoot
                assertTrue(bounds.right <= left && right <= 2160)
                (2..16).map { screen.pixel(bounds.right.toInt() - 14, (bounds.top + bounds.height * it / 20).toInt()) }
            }
            val original = edge()
            assertTrue(original.distinct().size > 4)
            screen.tap("credit-film-0")
            screen.tap("phone-detail-back")
            screen.settle()
            screen.picture("design-phone-inline-back-wide")
            assertEquals(original, edge())
            assertTrue(library.saves.isEmpty())
        }
    }

    @Test
    @Config(qualifiers = "w320dp-h640dp-port-xxhdpi")
    fun theNarrowPageKeepsAReadableCaptionAndLosesItWithAccess() {
        val library = CreditLibrary()
        library.screen(narrow = true).use { screen ->
            val list = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == "phone-compact-detail" }
            list.config[SemanticsActions.ScrollToIndex].action!!.invoke(3)
            screen.settle()
            screen.picture("design-phone-inline-narrow")
            assertTrue(screen.visible("Wes Anderson"))
            assertTrue(screen.says("credit-film-0").orEmpty().contains("87 min"))
            library.allowed = false
            screen.settle()
            assertNull(screen.says("phone-credit-row"))
            assertTrue(library.saves.isEmpty())
        }
    }

    private fun collection(narrow: Boolean = false) = show(false, narrow = narrow, shelf = { art ->
        art.HomeBackground {
            val jobs = rememberCoroutineScope()
            val controller = remember { CollectionSaveController(SaveServer(), jobs) }
            val collection = remember { shelfState(art) }
            AuthenticatedPhoneShell(PhoneShellDestination.Collections, {}, inspectionTitle = "After dark",
                connection = art.health, modalVisible = entry.visible, onConnections = entry::open) { inset ->
                PhoneCollectionsScreen(collection, controller, art.images, art.loader, entry.scope.canonicalServerUrl,
                    rememberLazyGridState(), { _, _ -> }, { member -> art.cards.find { it.route.mediaId == member.mediaId.id } },
                    { error("Member opened") }, { error("Play") }, modifier = Modifier.padding(inset),
                    layout = CollectionViewMode.Posters, imageScope = entry.scope)
            }
        }
    })

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun startFromTheCollectionHeaderAndReturnToItsMembers() {
        collection().use { screen ->
            screen.picture("design-phone-collection")
            assertTrue("Name the collection action", screen.visible("Connections"))
            assertEquals(0, reads)
            screen.tap("phone-header-connections")
            screen.picture("design-phone-patterns")
            assertEquals(connectionOrigin(null, shelfId)?.get("source"), requests.single()["source"])
            assertNull(entry.trail!!.current.cover)
            assertTrue(screen.visible("Denis Villeneuve · Director"))
            screen.select("Back")
            screen.picture("design-phone-collection-back")
            assertNull(entry.trail)
            assertTrue(screen.visible("After dark"))
            admitted = false
            screen.tap("phone-header-connections")
            assertNull(entry.trail)
            assertEquals(1, reads)
            assertEquals(0, writes)
        }
    }

    @Test
    @Config(qualifiers = "w320dp-h640dp-port-xxhdpi")
    fun theCollectionActionStillFitsBesideSearchAtLargeType() {
        collection(narrow = true).use { screen ->
            screen.picture("design-phone-collection-narrow")
            assertTrue(screen.says("phone-header-more").orEmpty().contains("More actions"))
            assertTrue(screen.says("phone-header-connections").orEmpty().contains("Connections"))
            screen.tap("phone-header-connections")
            assertEquals(connectionOrigin(null, shelfId)?.get("source"), requests.single()["source"])
            screen.select("Back")
            assertNull(entry.trail)
            assertEquals(0, writes)
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun previewSaveCancelThenVisitTheFirstFilm() {
        val server = SaveServer()
        val saves = object : CollectionTransport by server {
            override suspend fun destinations(authority: CollectionAuthority) =
                com.ferrex.android.core.api.ApiResult.Success(listOf(
                    CollectionSummary(CollectionIdentity("636f6c6c-0000-4000-8000-000000000001"),
                        "Weekend", "manual", CollectionOwner("user", authority.userId), CollectionVersion(1))))
        }
        show(false, cinema = true, fromPoster = true, homeRoute = { art ->
            val jobs = rememberCoroutineScope()
            val controller = remember {
                CollectionSaveController(saves, jobs, clock = { com.ferrex.presentation.core.Now(1_000_000uL, 1_762_700_000_000L) })
                    .also { it.bind(CollectionAuthority(entry.scope.canonicalServerUrl, entry.scope.userId!!, "preview")) }
            }
            val current = controller.state.collectAsState().value
            val actions = art.actions(entry) { _, key ->
                val card = art.cards.single { it.stableKey == key }
                opened += card.route
                inDetails.value = true
            }.copy(onSave = { _, _, route, title ->
                controller.open(CollectionSaveTarget(requireNotNull(CollectionMediaId.saveTarget(route)), title,
                    CollectionCaller(route, PhoneShellDestination.Home.name)))
            })
            art.Home(entry, actions, current.layer != null)
            CollectionSaveDialog(current, controller) { error("Unexpected open collection") }
        }).use { screen ->
            fun choose(row: Int) {
                val card = screen.holdArrival()
                val x = card.right + 65f
                val y = card.top + card.width * (.25f + row * .5f)
                screen.touch(ACTION_MOVE, x, y)
                screen.settle()
                screen.touch(ACTION_UP, x, y)
                screen.settle()
            }
            choose(1)
            screen.picture("design-phone-save-choice")
            assertTrue(screen.visible("Weekend"))
            screen.press(KEYCODE_BACK)
            screen.picture("design-phone-save-cancel")
            assertTrue(screen.visible("Science fiction"))
            assertTrue(server.adds.isEmpty())
            choose(0)
            screen.picture("design-phone-arrival-page")
            assertTrue(screen.visible("Arrival"))
            assertTrue(screen.says("credit-film-0").orEmpty().contains("Blade Runner 2049"))
            assertEquals("00000000-0000-4000-8000-000000000010", opened.single().mediaId)
            screen.tap("phone-detail-back")
            screen.picture("design-phone-after-details")
            assertTrue(screen.visible("Science fiction"))
            assertEquals(1, reads)
            assertEquals(0, writes)
        }
    }

    // Check actual pixels in the scrolling content. Layout can report a full
    // width even when a drawing layer clips the last part of the reveal.
    private fun RenderedScreen.assertOpenLine() {
        val line = ModernBrowseTheme.Teal.toArgb()
        val rows = (160 until height).filter { y -> pixel(width / 2, y) == line }
        if (rows.any { y -> pixel(60, y) == line && pixel(width - 60, y) == line }) return
        val spans = rows.take(8).map { y ->
            val xs = (0 until width).filter { x -> pixel(x, y) == line }
            "y=$y [${xs.first()}, ${xs.last()}]"
        }
        fail("The credit line must reach both margins on a $width px screen. Teal spans $spans")
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun phoneShowsAFullTitlePage() {
        show(false, cinema = true).use { screen ->
            screen.picture("design-phone")
            assertTrue(screen.visible("Dune"))
            assertTrue(screen.visible("ALSO DIRECTED BY"))
            assertTrue(screen.visible("Denis Villeneuve"))
            screen.select("Turn over, Arrival", "design-phone-turn")
            screen.picture("design-phone-reverse")
            screen.assertOpenLine()
            assertTrue(screen.visible("Start from Arrival"))
            assertEquals(1, reads)
            assertEquals(0, writes)
            screen.select("Back")
            assertFalse(screen.visible("Start from Arrival"))
            assertTrue(entry.visible)
            assertEquals(1, reads)
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun pickingForTwoPreservesBothCluesAcrossATimeLimitAndDetails() {
        show(false, cinema = true, pair = true).use { screen ->
            screen.select("Filters")
            screen.select("120 min")
            screen.picture("design-phone-for-two")
            assertEquals(120, requests.last()["filters"]!!.jsonObject["max_minutes"]!!.jsonPrimitive.int)
            assertTrue(screen.visible("Dune · Denis Villeneuve · Director"))
            assertTrue(screen.visible("Nocturnal Animals · Amy Adams · Cast"))
            screen.select("Turn over, Arrival")
            screen.picture("design-phone-for-two-reverse")
            screen.select("Back")
            screen.select("Details, Arrival")
            assertEquals("00000000-0000-4000-8000-000000000010", opened.single().mediaId)
            inDetails.value = false
            screen.settle()
            assertEquals(requests[2], requests.last())
            assertTrue(screen.visible("Filters · ≤ 120 min"))
            assertEquals(0, writes)
        }
    }

    @Test
    @Config(qualifiers = "w320dp-h640dp-port-xxhdpi")
    fun narrowPhoneCanReturnFromTheExpandedPosterWithoutAnotherRead() {
        show(false, cinema = true, narrow = true).use { screen ->
            screen.picture("design-phone-narrow")
            screen.select("Turn over, Arrival")
            screen.picture("design-phone-narrow-reverse")
            screen.select("Back")
            assertTrue(entry.visible)
            assertEquals(1, reads)
            assertEquals(0, writes)
        }
    }

    private fun RenderedScreen.arrival() = nodes().first { node ->
        node.config.getOrNull(SemanticsActions.OnLongClick)?.label == "Turn over, Arrival" &&
            node.boundsInRoot.width > 0 && node.boundsInRoot.height > 0
    }

    private fun RenderedScreen.holdArrival() = arrival().boundsInRoot.also { card ->
        touch(ACTION_DOWN, card.center.x, card.top + card.width * .6f)
        advanceFrames(android.view.ViewConfiguration.getLongPressTimeout() / 16 + 3)
        settle()
    }

    @Test
    fun enoughRoomForASelectionEvenOnASmallPoster() {
        val menu = PosterMenu(PosterShape.Portrait, PosterAction.entries)
        val height = menu.height(104f, 220f, 48f)
        assertEquals(192f, height)
        val drag = PosterHold(menu, height, Offset(43f, 70f), 8f)
        drag.move(Offset(44f, 68f))
        assertNull(drag.release(Offset(44f, 68f)))
        drag.move(Offset(-100f, 49f))
        assertEquals(PosterAction.Save, drag.selected)
        drag.move(Offset(230f, 133f))
        assertEquals(PosterAction.Select, drag.selected)
        drag.move(Offset(280f, 202f))
        assertNull(drag.selected)
        drag.move(Offset(-162f, 185f))
        assertNull(drag.release(Offset(-162f, 127f)))
        assertEquals(PosterAction.Connections, drag.release(Offset(-162f, 175f)))
    }

    @Test
    @Config(qualifiers = "w320dp-h640dp-port-xxhdpi")
    fun aHoldWithoutAPickAndAnInterruptedHoldBothReturnToThePoster() {
        show(false, cinema = true, fromPoster = true, narrow = true).use { screen ->
            val card = screen.holdArrival()
            screen.touch(ACTION_UP, card.center.x, card.top + card.width * .6f)
            screen.settle()
            screen.holdArrival()
            screen.touch(ACTION_MOVE, card.right + 48, card.top + card.width * 1.2f)
            screen.settle()
            screen.picture("design-home-phone-large-turn")
            screen.touch(ACTION_CANCEL, card.right + 48, card.top + card.width * 1.2f)
            screen.settle()
            assertEquals(0, reads)
            val face = screen.arrival().config
            assertTrue(face.getOrNull(SemanticsActions.CustomActions).orEmpty().any { it.label == "Save to collection" })
            assertTrue(face[SemanticsActions.OnLongClick].action!!.invoke())
            screen.settle()
            assertTrue(screen.visible("Connections"))
            screen.press(KEYCODE_BACK)
            assertFalse(screen.visible("Connections"))
            assertEquals(0, reads)
            val explore = screen.arrival().config[SemanticsActions.CustomActions].single { it.label == "Connections" }
            assertTrue(explore.action())
            screen.settle()
            assertEquals(1, reads)
            assertTrue(entry.visible)
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun leavingTheActiveFrameWhileHoldingCannotOpenTheOldFilm() {
        show(false, cinema = true, fromPoster = true).use { screen ->
            val card = screen.holdArrival()
            val x = card.right + 100f
            val y = card.top + card.width * 1.25f
            screen.touch(ACTION_MOVE, x, y)
            screen.settle()
            admitted = false
            screen.touch(ACTION_UP, x, y)
            screen.settle()
            assertFalse(entry.visible)
            assertTrue(entry.images.isEmpty())
            assertEquals(0, reads)
            assertEquals(0, writes)
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun followTheDirectorFromHomeThroughDetailsAndBack() {
        show(false, cinema = true, fromPoster = true).use { screen ->
            screen.picture("design-home-phone")
            val card = screen.holdArrival()
            screen.picture("design-home-phone-hold")
            val x = card.right + 65f
            screen.touch(ACTION_MOVE, x, card.top + card.width * .28f)
            screen.settle()
            screen.picture("design-home-phone-details")
            screen.touch(ACTION_MOVE, x, card.top + card.width * .75f)
            screen.settle()
            screen.picture("design-home-phone-save")
            screen.touch(ACTION_MOVE, x, card.bottom + 30)
            screen.touch(ACTION_UP, x, card.bottom + 30)
            screen.settle()
            assertFalse(entry.visible)
            assertEquals(0, reads)
            screen.holdArrival()
            val y = card.top + card.width * 1.25f
            screen.touch(ACTION_MOVE, x, y)
            screen.settle()
            screen.picture("design-home-phone-turn")
            assertEquals(0, reads)
            screen.touch(ACTION_UP, x, y)
            screen.settle()
            screen.picture("design-phone-arrival")
            val origin = entry.trail!!.current
            assertEquals("00000000-0000-4000-8000-000000000010", origin.cover?.iid)
            assertTrue(requireNotNull(origin.backdrop) in entry.images)
            assertTrue(screen.visible("Denis Villeneuve"))
            assertTrue(screen.visible("Blade Runner 2049"))
            screen.select("Turn over, Blade Runner 2049")
            screen.picture("design-phone-arrival-reverse")
            screen.assertOpenLine()
            screen.select("Back")
            assertEquals(1, reads)
            screen.select("Details, Blade Runner 2049")
            screen.picture("design-phone-blade-runner")
            assertTrue(screen.visible("Back to Connections"))
            assertEquals("00000000-0000-4000-8000-000000000011", opened.single().mediaId)
            val detailArt = screen.nodes().first {
                it.config.getOrNull(androidx.compose.ui.semantics.SemanticsProperties.TestTag) == "phone-detail-connection-art"
            }.boundsInRoot
            screen.touch(ACTION_DOWN, detailArt.center.x, detailArt.center.y)
            screen.advanceFrames(android.view.ViewConfiguration.getLongPressTimeout() / 16 + 30)
            screen.touch(ACTION_MOVE, detailArt.right + 96, detailArt.bottom - 62)
            screen.settle()
            screen.picture("design-phone-title-turn")
            screen.touch(ACTION_CANCEL, detailArt.right + 96, detailArt.bottom - 62)
            screen.settle()
            assertEquals(2, reads)
            assertTrue(screen.says("credit-film-0").orEmpty().contains("Arrival"))
            screen.tap("phone-detail-connection-art")
            screen.picture("design-phone-credits")
            assertEquals(connectionOrigin(opened.single(), null)?.get("source"), requests.last()["source"])
            assertTrue(requests.last().containsKey("expected"))
            assertTrue(screen.visible("Arrival"))
            screen.select("Back")
            assertTrue(screen.visible("Blade Runner 2049"))
            assertTrue(screen.says("credit-film-0").orEmpty().contains("Arrival"))
            screen.tap("phone-detail-back")
            assertFalse(inDetails.value)
            screen.picture("design-phone-return")
            assertEquals(4, reads)
            assertEquals(requests.first(), requests.last())
            assertTrue(screen.visible("Blade Runner 2049"))
            screen.select("Back")
            assertFalse(entry.visible)
            assertTrue(entry.images.isEmpty())
            assertTrue(screen.visible("Science fiction"))
            assertEquals(0, writes)
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun remoteOrOldServerFailureCanRefreshButNeverReplaysASave() {
        failRead = true
        show(false).use { screen ->
            assertTrue(screen.visible("Refresh"))
            screen.picture("design-phone-error")
            failRead = false
            screen.select("Refresh")
            screen.select("See all matches")
            failWrite = true
            screen.picture("design-phone-missing-art")
            screen.select("Follow this connection")
            screen.picture("design-phone-uncertain")
            assertTrue(screen.visible("Refresh"))
            assertFalse(screen.visible("Signal"))
            screen.select("Refresh")
            assertTrue(screen.visible("Unfollow"))
            assertEquals(1, writes)
            failWrite = false
            screen.select("Unfollow")
            assertTrue(screen.visible("Follow this connection"))
            assertEquals(2, writes)
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun closingWhileLoadingDiscardsTheReply() {
        val gate = CompletableDeferred<Unit>()
        pending = gate
        show(false).use { screen ->
            assertTrue(screen.visible("Checking your library…"))
            screen.picture("design-phone-loading")
            screen.select("Close")
            gate.complete(Unit)
            screen.settle()
            assertFalse(screen.visible("Shelf"))
            assertFalse(entry.visible)
            assertTrue(entry.images.isEmpty())
            assertEquals(0, writes)
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun inactiveFramesAndDeniedLibrariesCannotReuseAPosterAction() {
        show(false).use { screen ->
            val route = ConnectionLink(SearchMediaId(SearchMediaType.Movie, film), library).route()!!
            val trails = mutableStateMapOf<ULong, ConnectionTrail>()
            val home = ConnectionEntry(entry.scope, entry.reader, 2uL, null, trails) { admitted }
            home.openPoster(route.copy(libraryId = "00000000-0000-4000-8000-000000000088"))
            assertFalse(home.visible)
            admitted = false
            home.openPoster(route)
            assertFalse(home.visible)
            admitted = true
            home.openPoster(route)
            assertEquals(connectionOrigin(route, null), home.trail?.root)
            val child = ConnectionEntry(entry.scope, entry.reader, 3uL, home.trail!!.root, trails) { admitted }
            assertNull(child.callerLabel(home.frame))
            val selected = SearchMediaId(SearchMediaType.Movie, film)
            home.replace(home.trail!!, home.trail!!.select(0, selected.copy(type = SearchMediaType.Series)))
            assertNull(child.callerLabel(home.frame))
            home.replace(home.trail!!, home.trail!!.select(0, selected))
            assertEquals("Connections", child.callerLabel(home.frame))
            assertNull(child.callerLabel(1uL))
            val direct = home.trail!!.advance(buildJsonObject { put("view", "choose") }, 0, turnedTitle = selected)
            home.replace(home.trail!!, direct.back()!!)
            assertNull(child.callerLabel(home.frame))
            home.replace(home.trail!!, home.trail!!.select(0, selected))
            admitted = false
            assertNull(child.callerLabel(home.frame))
            admitted = true
            val lost = home.trail!!
            home.replace(lost, null)
            assertNull(child.callerLabel(home.frame))
            home.openPoster(route)
            home.replace(lost, null)
            assertTrue(home.visible)
            home.replace(home.trail!!, null)
            home.retire()
            home.openPoster(route)
            assertFalse(home.visible)
            screen.select("Close")
        }
    }
}
