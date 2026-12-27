package com.ferrex.android.ui.connections

import android.app.Application
import android.view.KeyEvent.KEYCODE_BACK
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.ui.graphics.toArgb
import com.ferrex.android.core.search.*
import com.ferrex.android.ui.RenderedScreen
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

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun followTheDirectorFromHomeThroughDetailsAndBack() {
        show(false, cinema = true, fromPoster = true).use { screen ->
            screen.picture("design-home-phone")
            screen.select("Turn over, Arrival")
            screen.picture("design-home-phone-turn")
            screen.select("Show poster, Arrival")
            screen.select("Turn over, Arrival")
            screen.press(KEYCODE_BACK)
            assertFalse(screen.visible("Connections"))
            assertEquals(0, reads)
            screen.select("Turn over, Arrival")
            screen.select("Connections")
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
            screen.tap("phone-detail-connection-art")
            screen.picture("design-phone-credits")
            assertEquals(connectionOrigin(opened.single(), null)?.get("source"), requests.last()["source"])
            assertTrue(requests.last().containsKey("expected"))
            assertTrue(screen.visible("Arrival"))
            screen.select("Back")
            assertTrue(screen.visible("Blade Runner 2049"))
            assertFalse(screen.visible("Arrival"))
            screen.tap("phone-detail-back")
            assertFalse(inDetails.value)
            screen.picture("design-phone-return")
            assertEquals(3, reads)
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
