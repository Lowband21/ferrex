package com.ferrex.android.tv.ui

import android.app.Application
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.semantics.*
import com.ferrex.android.core.appearance.LocalSelectedBackground
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.RouteRestoreIdentity
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.ui.home.rememberPersonalLibraries
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.ui.theme.FerrexTheme
import kotlinx.coroutines.*
import kotlinx.coroutines.test.StandardTestDispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode
import org.robolectric.shadows.ShadowDialog
import java.time.Duration

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28, 35], application = Application::class, qualifiers = "w960dp-h540dp-land-mdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class TvCatalogEntryTest {
    @Test fun remoteSelectsPrivateOnlyLibraryThroughTheNormalPickerAndWithdrawalClearsIt() = exercise(false)
    @Test fun musicOnlyOpensDirectlyOnAlbumsWithMusicNavigation() = exercise(true)

    private fun exercise(music: Boolean) {
        val family = if (music) "music" else "personal_videos"
        val kind = if (music) "music.release" else "personal.video"
        MockWebServer().use { server ->
            val account = "00000000-0000-4000-8000-000000000001"
            val host = "00000000-0000-4000-8000-000000000002"
            val scope = """"account_id":"$account","server_id":"$host","policy_revision":2,"corpus_revision":3"""
            val library = "00000000-0000-4000-8000-000000000003"
            val item = "00000000-0000-4000-8000-000000000004"
            // Management ownership applies only to private Personal Videos.
            val owned = if (music) "[]" else """["$library"]"""
            server.enqueue(MockResponse().setHeader("x-ferrex-catalog-version", "1").setBody(
                """{"status":"success","data":{"version":"1","scope":{$scope},"value":{
                    "access":{$scope,"permitted_library_ids":["$library"],"verified_at":"2026-01-01T00:00:00Z","expires_at":"2026-01-02T00:00:00Z"},
                    "libraries":[{"id":"$library","name":"Journeys","family":"$family","enabled":true,"private":${!music}}],
                    "controls":{"create":true,"scan":true,"owned":$owned}}}}"""
            ))
            server.enqueue(MockResponse().setHeader("x-ferrex-catalog-version", "1").setBody(
                """{"status":"success","data":{"version":"1","scope":{$scope},"value":{
                    "library":"$library","revision":1,"entries":[{"target":{"library":"$library","item":"$item"},
                    "kind":"$kind","title":"Lake","revision":1,"available":true}]}}}"""
            ))
            val url = server.url("/").toString().trimEnd('/')
            val route = RouteRestoreBinding(RouteRestoreIdentity(url, account, "login", host), "session", "scope", 7, setOf(library))
            var binding by mutableStateOf<LibraryIndexBinding?>(LibraryIndexBinding(route, 2, 3))
            val transport = OkHttpLibraryIndexTransport { captured -> LibraryIndexCredentials("tester") { binding == captured } }
            var rendered: CatalogScreen? = null
            var privateFocus: TvFocusRestorer? = null
            val cacheScope = ServerCacheScope.from(url, account)
            // Use the Leanback window and layout clock from TvRowViewportTest.
            android.os.Trace::class.java.getDeclaredMethod("setAppTracingAllowed", Boolean::class.javaPrimitiveType)
                .apply { isAccessible = true }.invoke(null, false)
            val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            Shadows.shadowOf(activity.get().packageManager).setSystemFeature(PackageManager.FEATURE_LEANBACK, true)
            activity.visible()
            val root = activity.get().window.decorView
            val focus = TvFocusRestorer("browse")
            focus.record(TvGridFocusPolicy.SURFACE_TOP_CONTROLS, "library")
            val bitmap = Bitmap.createBitmap(960, 540, Bitmap.Config.ARGB_8888)
            val canvas = Canvas(bitmap)
            val clock = BroadcastFrameClock()
            val dispatcher = StandardTestDispatcher()
            val composer = Recomposer(dispatcher + clock)
            val runner = CoroutineScope(dispatcher + clock).launch { composer.runRecomposeAndApplyChanges() }
            var frame = 0L
            fun front() = ShadowDialog.getLatestDialog()?.takeIf { it.isShowing }
            fun views(view: View): List<View> = listOf(view) + if (view is ViewGroup)
                (0 until view.childCount).flatMap { views(view.getChildAt(it)) } else emptyList()
            var focusedWindow = root
            root.dispatchWindowFocusChanged(true)
            fun draw() {
                repeat(8) {
                    Snapshot.sendApplyNotifications()
                    dispatcher.scheduler.runCurrent()
                    clock.sendFrame(++frame * 16_000_000)
                    dispatcher.scheduler.runCurrent()
                    Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(48))
                    val current = front()?.window?.decorView ?: root
                    if (focusedWindow !== current) {
                        focusedWindow.dispatchWindowFocusChanged(false)
                        current.dispatchWindowFocusChanged(true)
                        focusedWindow = current
                    }
                    for (panel in listOfNotNull(root, front()?.window?.decorView)) {
                        views(panel).forEach { it.forceLayout() }
                        panel.measure(View.MeasureSpec.makeMeasureSpec(960, View.MeasureSpec.EXACTLY),
                            View.MeasureSpec.makeMeasureSpec(540, View.MeasureSpec.EXACTLY))
                        panel.layout(0, 0, 960, 540)
                        panel.draw(canvas)
                    }
                }
            }
            fun press(code: Int) {
                activity.get().dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, code))
                activity.get().dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, code))
                draw()
            }
            try {
                activity.get().setContent(parent = composer) {
                    FerrexTheme {
                        val libraries = rememberPersonalLibraries(binding, transport) { fail("Unexpected re-verification") }
                        // The response can update the live state during the last
                        // frame. Check the snapshot applied with these controls.
                        val screen = libraries?.screen
                        val selected = screen?.selected
                        val localFocus = remember(selected) { TvFocusRestorer("personal") }
                        SideEffect { rendered = screen; privateFocus = localFocus }
                        // TvHomeScreen supplies a shared background over the entire Browse destination.
                        CompositionLocalProvider(LocalSelectedBackground provides true) {
                            TvLibraryGridScreen(
                                tab = HomeLibraryTab.Movies, selectedMovieInfo = null, selectedSeriesInfo = null,
                                movieLibraryInfos = emptyList(), seriesLibraryInfos = emptyList(),
                                selectedMovieLibraryId = null, selectedSeriesLibraryId = null,
                                cachedMovieLibraryIds = emptySet(), cachedSeriesLibraryIds = emptySet(),
                                onSelectedMovieLibrary = { fail() }, onSelectedSeriesLibrary = { fail() }, onSelectedTab = { fail() },
                                browseQuery = TvBrowseQueryPresentation(
                                    LibraryBrowseControlsState(), null, false, "fixture",
                                    LibraryBrowseControlsCallbacks({}, {}, {}, {}, {}), { fail() }, false, {},
                                ),
                                indexedMovieCards = IndexedMovieCards(emptyList(), 0, 0), selectedSeriesCards = emptyList(),
                                fullMovieCount = 0, fullSeriesCount = 0, libraryFreshness = LibraryFreshness.Empty,
                                retryAllLabel = "Refresh", imageResolutions = emptyMap(), imageLoader = null,
                                scope = cacheScope, focusRestorer = if (selected == null) focus else localFocus,
                                gridState = remember { androidx.compose.foundation.lazy.grid.LazyGridState() },
                                onSelect = { fail() }, onSyncSelected = {}, onRetryAll = {}, onClearSelected = {},
                                onClearAll = {}, onChangeServer = {}, onResetConnection = {}, onOpenDiagnostics = {},
                                viewMode = BrowseViewMode.Posters, onViewModeChanged = { fail() },
                                presentation = { null }, onPlay = null, playable = { false }, playLabel = { "Play" },
                                personal = libraries,
                            )
                        }
                    }
                }
                fun until(condition: () -> Boolean) {
                    val end = System.nanoTime() + 10_000_000_000L
                    do {
                        draw()
                        if (condition()) return
                        Thread.sleep(10)
                    } while (System.nanoTime() < end)
                    error("The requested library state did not appear. Last focus ${focus.state.lastTarget("browse")}")
                }
                if (music) {
                    until { rendered?.busy == false && hasText(root, "Lake") }
                    assertEquals("albums", rendered?.shelf)
                    assertEquals("/api/v1/catalog/libraries", server.takeRequest().path)
                    val albums = server.takeRequest()
                    assertEquals("/api/v1/catalog/page", albums.path)
                    assertTrue(albums.body.readUtf8().contains("\"albums\""))
                    assertEquals(2, server.requestCount)
                    for (label in listOf("Albums", "Artists", "Songs", "Videos", "Playlists", "Explore")) {
                        assertTrue(label, hasText(root, label))
                    }
                    for (label in listOf("Wide", "Posters", "Sort & filter", "Search this library")) {
                        assertFalse(label, hasText(root, label))
                    }
                    assertEquals(0, activity.get().window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE)
                    press(KeyEvent.KEYCODE_DPAD_DOWN)
                    assertEquals(TvGridFocusPolicy.SURFACE_CARDS, privateFocus?.state?.lastTarget("personal")?.surface)
                    press(KeyEvent.KEYCODE_DPAD_UP)
                    assertEquals(TvGridFocusPolicy.SURFACE_TOP_CONTROLS, privateFocus?.state?.lastTarget("personal")?.surface)
                    return
                }
                until { rendered?.personalLibraries?.size == 1 }
                assertEquals("library", focus.state.lastTarget("browse")?.item)
                assertFalse(hasText(root, "Sort & filter"))
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                val dialog = requireNotNull(front())
                val window = requireNotNull(dialog.window)
                until { hasText(window.decorView, "Journeys · Personal Videos") }
                assertTrue(window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0)
                assertFalse(hasText(window.decorView, "Add library"))
                assertEquals(1, server.requestCount)
                val request = server.takeRequest()
                assertEquals("/api/v1/catalog/libraries", request.path)
                assertEquals("Bearer tester", request.getHeader("Authorization"))
                dialog.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_CENTER))
                dialog.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DPAD_CENTER))
                until { !dialog.isShowing && hasText(root, "Lake") }
                assertEquals("/api/v1/catalog/page", server.takeRequest().path)
                assertEquals(library, rendered?.selected?.id)
                assertFalse(hasText(root, "Scan folders"))
                assertFalse(hasText(root, "Sort & filter"))
                press(KeyEvent.KEYCODE_DPAD_UP)
                for (target in listOf("browse-wide", "browse-posters", "status-more")) {
                    press(KeyEvent.KEYCODE_DPAD_RIGHT)
                    assertEquals(target, privateFocus?.state?.lastTarget("personal")?.item)
                }
                assertTrue(activity.get().window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0)
                // A replacement ready grant can skip the offline frame.
                // Retire the old choice, actions and artwork immediately.
                server.enqueue(MockResponse().setResponseCode(426))
                binding = LibraryIndexBinding(route.copy(epoch = 8), 2, 3)
                until { server.requestCount == 3 && rendered?.busy == false }
                assertFalse(hasText(root, "Lake"))
                assertFalse(hasText(root, "Journeys"))
                assertFalse(hasText(root, "Catalog"))
                assertNull(rendered?.selected)
                binding = null
                draw()
                assertNull(rendered)
                assertEquals(0, activity.get().window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE)
            } finally {
                // Dispose the grid and finish its posted frame work while the
                // test still owns the window and its Compose dispatcher.
                views(root).filterIsInstance<ComposeView>().forEach { it.disposeComposition() }
                composer.cancel()
                runner.cancel()
                dispatcher.scheduler.runCurrent()
                activity.pause().stop().destroy()
                Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(48))
                bitmap.recycle()
            }
        }
    }

    private fun hasText(root: View, text: String): Boolean {
        fun contains(node: SemanticsNode): Boolean {
            if (node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == text } == true) return true
            return node.children.any(::contains)
        }
        val owner = root.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }
            ?.invoke(root) as? SemanticsOwner
        if (owner != null) return contains(owner.rootSemanticsNode)
        return root is ViewGroup && (0 until root.childCount).any { hasText(root.getChildAt(it), text) }
    }
}
