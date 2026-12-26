package com.ferrex.android.ui.connections

import android.app.Application
import android.view.KeyEvent.KEYCODE_DPAD_CENTER
import android.view.KeyEvent.KEYCODE_DPAD_DOWN
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.*
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.theme.FerrexTheme
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/** Use the product dialog, its focus requests and the real scope checks. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class ConnectionsScreenTest {
    private val film = "00000000-0000-4000-8000-000000000004"
    private val library = "00000000-0000-4000-8000-000000000002"
    private val opened = mutableListOf<MediaRouteArgs>()
    private val inDetails = mutableStateOf(false)
    private var reads = 0
    private var writes = 0
    private lateinit var entry: ConnectionEntry

    private fun show(tv: Boolean): RenderedScreen {
        val scope = verifiedTestScope("https://fixture.invalid", "00000000-0000-4000-8000-000000000001", listOf(library))
        val grant = ContentAccessAuthority.snapshot(scope)!!.connectionAuthority()
        val root = connectionOrigin(null, "00000000-0000-4000-8000-000000000003")!!
        val next = JsonObject(root + ("topic" to JsonPrimitive("keyword:radio")))
        val saved = ConnectionInterest("keyword:radio", true, grant)
        val link = ConnectionLink(SearchMediaId(SearchMediaType.Movie, film), library)
        val card = ConnectionCard("Signal", "97 min", listOf("Radio operator"), link, emptyList())
        val coverage = ConnectionCoverage(4, 3, 0, 0, 0, 0, 0)
        val backend = object : MediaSearchTransport {
            override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("Unused")
            override suspend fun connections(scope: ServerCacheScope, request: JsonObject): ApiResult<ConnectionPage> {
                reads++
                val more = request.containsKey("topic")
                val choices = if (more) emptyList() else listOf(ConnectionAction("See all matches", next))
                val groups = if (more) listOf(ConnectionGroup("similarity", "Radio", "", listOf(card), emptyList(),
                    if (tv) null else saved.copy(follow = writes == 0))) else emptyList()
                return ApiResult.Success(ConnectionPage(if (more) "Results" else "Shelf", "", choices, groups,
                    coverage = coverage, authority = grant))
            }
            override suspend fun connectionInterest(scope: ServerCacheScope, change: ConnectionInterest): ApiResult<ConnectionInterest> {
                assertEquals(saved, change)
                writes++
                return ApiResult.Success(change)
            }
        }
        entry = ConnectionEntry(scope, ConnectionReader(backend), 1uL, root, mutableStateMapOf()) { true }
        entry.open()
        return RenderedScreen(if (tv) 1920 else 1080, if (tv) 1080 else 2280, television = tv) {
            FerrexTheme {
                if (!inDetails.value) {
                    ConnectionDialog(entry, tv, emptyMap(), null) {
                        opened.add(it)
                        inDetails.value = true
                        true
                    }
                }
            }
        }
    }

    private fun RenderedScreen.select(label: String) {
        val button = nodes().single { node ->
            node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == label } &&
                node.config.getOrNull(SemanticsActions.OnClick) != null
        }
        assertTrue(button.config[SemanticsActions.OnClick].action!!.invoke())
        settle()
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun remoteCanReachTheSuggestedTitleFromTheDialogHeader() {
        show(true).use { screen ->
            assertTrue(screen.visible("Shelf"))
            assertEquals("Back", screen.focused())
            screen.press(KEYCODE_DPAD_DOWN, KEYCODE_DPAD_CENTER)
            assertTrue(screen.visible("Signal"))
            screen.press(KEYCODE_DPAD_DOWN, KEYCODE_DPAD_CENTER)
            assertEquals(film, opened.single().mediaId)
            assertEquals(0, writes)
            // Mimic revealing the parent frame. Only the request survives.
            inDetails.value = false
            screen.settle()
            assertTrue(screen.visible("Signal"))
            assertTrue(screen.focused().orEmpty().contains("Details"))
            assertEquals(3, reads)
            screen.picture("connections-tv")
            screen.select("Back")
            assertTrue(screen.visible("Shelf"))
            assertEquals(4, reads)
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun followRequiresAnExplicitTapAndReturningRereadsTheShelf() {
        show(false).use { screen ->
            screen.select("See all matches")
            assertTrue(screen.visible("Signal"))
            assertEquals(0, writes)
            screen.picture("connections-phone")
            screen.select("Follow this reason")
            assertTrue(screen.visible("Unfollow"))
            screen.select("Details")
            assertEquals(film, opened.single().mediaId)
            inDetails.value = false
            screen.settle()
            assertTrue(screen.visible("Unfollow"))
            screen.select("Back")
            assertTrue(screen.visible("Shelf"))
            assertEquals(5, reads)
            assertEquals(1, writes)
            screen.select("Close")
            assertFalse(entry.visible)
        }
    }
}
