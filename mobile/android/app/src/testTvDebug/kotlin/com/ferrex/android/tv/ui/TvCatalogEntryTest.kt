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
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.semantics.*
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.RouteRestoreIdentity
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.ui.home.CatalogEntry
import com.ferrex.android.ui.home.CatalogLaunch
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
    @Test fun remoteOpensPrivateCatalogWithoutOrdinaryLibrariesAndWithdrawalClosesIt() {
        MockWebServer().use { server ->
            val account = "00000000-0000-4000-8000-000000000001"
            val host = "00000000-0000-4000-8000-000000000002"
            val scope = """"account_id":"$account","server_id":"$host","policy_revision":2,"corpus_revision":3"""
            server.enqueue(MockResponse().setHeader("x-ferrex-catalog-version", "1").setBody(
                """{"status":"success","data":{"version":"1","scope":{$scope},"value":{
                    "access":{$scope,"permitted_library_ids":[],"verified_at":"2026-01-01T00:00:00Z","expires_at":"2026-01-02T00:00:00Z"},
                    "libraries":[],"controls":{"create":true,"scan":true,"owned":[]}}}}"""
            ))
            val url = server.url("/").toString().trimEnd('/')
            val route = RouteRestoreBinding(RouteRestoreIdentity(url, account, "login", host), "session", "scope", 7, emptySet())
            var binding by mutableStateOf<LibraryIndexBinding?>(LibraryIndexBinding(route, 2, 3))
            val transport = OkHttpLibraryIndexTransport { captured -> LibraryIndexCredentials("tester") { binding == captured } }
            val launch = CatalogLaunch()
            // Use the Leanback window and layout clock from TvRowViewportTest.
            android.os.Trace::class.java.getDeclaredMethod("setAppTracingAllowed", Boolean::class.javaPrimitiveType)
                .apply { isAccessible = true }.invoke(null, false)
            val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            Shadows.shadowOf(activity.get().packageManager).setSystemFeature(PackageManager.FEATURE_LEANBACK, true)
            activity.visible()
            val root = activity.get().window.decorView
            val focus = TvFocusRestorer("browse")
            val toolbar = FocusRequester()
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
                        TvBrowseHeader(
                            actions = tvGridTopActions(
                                onCatalog = if (binding == null) null else { { launch.visible = true } },
                                selectedLibrary = null, hasCards = false, viewMode = BrowseViewMode.Wide,
                                onViewModeChanged = { fail("Catalog changed layout") },
                                onSortFilter = { fail() }, onLibrary = { fail() }, onStatus = { fail() },
                            ),
                            focusRestorer = focus,
                            autoFocus = TvGridFocusPolicy.preferredSurface(focus.state.lastTarget("browse"), false) ==
                                TvGridFocusPolicy.SURFACE_TOP_CONTROLS,
                            toolbarEntry = toolbar, onMoveDown = { false },
                        )
                        CatalogEntry(binding, transport, launch, { fail() }, showButton = false) { _, _, _, _ -> false }
                    }
                }
                draw()
                // Enter via the grid's toolbar requester after layout. All
                // movement inside the header must come from remote events.
                toolbar.requestFocus()
                draw()
                assertEquals("library", focus.state.lastTarget("browse")?.item)
                for (target in listOf("browse-wide", "browse-posters", "catalog")) {
                    press(KeyEvent.KEYCODE_DPAD_RIGHT)
                    assertEquals(target, focus.state.lastTarget("browse")?.item)
                }
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertTrue("D-pad did not reach Catalog", launch.visible)
                val dialog = requireNotNull(front())
                val window = requireNotNull(dialog.window)
                assertTrue(window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0)
                val until = System.nanoTime() + 10_000_000_000L
                while (!canCreate(window.decorView)) {
                    check(System.nanoTime() < until) { "The empty directory did not offer creation" }
                    Thread.sleep(10)
                    draw()
                }
                val request = server.takeRequest()
                assertEquals("/api/v1/catalog/libraries", request.path)
                assertEquals("Bearer tester", request.getHeader("Authorization"))
                // The host can replace one verified grant with another in
                // one composition. The new visit must start without the
                // previous owner's controls, even before its first answer.
                server.enqueue(MockResponse().setResponseCode(426))
                binding = LibraryIndexBinding(route.copy(epoch = 8), 2, 3)
                draw()
                assertFalse(dialog.isShowing)
                val replacement = requireNotNull(front())
                assertFalse(canCreate(requireNotNull(replacement.window).decorView))
                binding = null
                draw()
                assertFalse(replacement.isShowing)
            } finally {
                activity.pause().stop().destroy()
                composer.cancel()
                runner.cancel()
                dispatcher.scheduler.runCurrent()
                bitmap.recycle()
            }
        }
    }

    private fun canCreate(root: View): Boolean {
        fun hasButton(node: SemanticsNode): Boolean {
            if (node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == "New Personal Videos library" } == true &&
                node.config.getOrNull(SemanticsActions.OnClick) != null && node.config.getOrNull(SemanticsProperties.Disabled) == null) return true
            return node.children.any(::hasButton)
        }
        val owner = root.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }
            ?.invoke(root) as? SemanticsOwner
        if (owner != null) return hasButton(owner.rootSemanticsNode)
        return root is ViewGroup && (0 until root.childCount).any { canCreate(root.getChildAt(it)) }
    }
}
