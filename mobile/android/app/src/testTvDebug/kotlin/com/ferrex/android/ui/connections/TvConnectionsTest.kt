package com.ferrex.android.ui.connections

import android.app.Application
import android.view.KeyEvent.KEYCODE_BACK
import android.view.KeyEvent.KEYCODE_DPAD_CENTER
import android.view.KeyEvent.KEYCODE_DPAD_DOWN
import android.view.KeyEvent.KEYCODE_DPAD_LEFT
import android.view.KeyEvent.KEYCODE_DPAD_RIGHT
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import com.ferrex.android.core.search.*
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
            screen.press(KEYCODE_BACK)
            assertEquals(start.current.backdrop, entry.trail!!.current.backdrop)
            assertEquals(0, writes)
        }
    }
}
