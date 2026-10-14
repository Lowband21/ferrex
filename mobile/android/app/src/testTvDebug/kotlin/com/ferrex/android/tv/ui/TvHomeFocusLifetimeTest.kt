package com.ferrex.android.tv.ui

import android.app.Application
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.Snapshot
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.home.*
import com.ferrex.android.core.watch.*
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
@OptIn(ExperimentalCoroutinesApi::class)
class TvHomeFocusLifetimeTest {
    private fun row(id: String, count: Int): HomeFeatureRow {
        val cards = List(count) { i ->
            val route = MediaRouteArgs(BrowseMediaType.Movie, "movie-$i", "library", BrowseSourceSurface.HomeShelf)
            HomeFeatureCard(LibraryMediaCard("item-$i", "Movie $i", "", "", route, null, null, null), route,
                ContinueWatchingCard("item-$i", "Movie $i", "", "", null, ContinueWatchingProgressState.Pending, null, route))
        }
        return HomeFeatureRow(id, id, "", HomeRowKind.Collection, HomeRowState.Ready, cards)
    }

    /** Actual production effect/remount: vanished Retry/row, offscreen reveal and exact rail retention. */
    @Test fun readyFallbackAndDetailsReturnKeepRailIdentityAndRevealBeforeFocus() = runTest {
        val a = row("a", 12); val b = row("b", 3)
        val focus = TvFocusRestorer("home")
        focus.record("home-service-status", "retry-home")
        var home by mutableStateOf(HomeFeatureState(HomeStatus.Loading, "Loading", "", emptyList()))
        var homeVisible by mutableStateOf(true)
        var visible by mutableStateOf((0..4).map { "item-$it" })
        var rails: MutableMap<String, LazyListState>? = null
        var mounted: LazyListState? = null
        var preferred: String? = null
        val events = mutableListOf<String>()
        val clock = BroadcastFrameClock()
        val recomposer = Recomposer(backgroundScope.coroutineContext)
        val composition = Composition(NoNodes(), recomposer)
        backgroundScope.launch(clock) { recomposer.runRecomposeAndApplyChanges() }
        composition.setContent {
            val retained = rememberTvHomeRailStates("same-authority")
            SideEffect { rails = retained }
            if (homeVisible) {
                val surface = tvHomePreferredSurface(home, focus.state.lastTarget("home")?.surface, false, false)
                SideEffect { preferred = surface; mounted = null }
                home.rows.forEach { r -> key(r.key) {
                    val state = retained.getOrPut(r.key) { LazyListState() }
                    val keys = r.items.map { it.card.stableKey }
                    val target = keys.firstOrNull()?.let { focus.restoreItem(r.surfaceKey, keys, it) }
                    SideEffect { if (surface == r.surfaceKey) mounted = state }
                    RestoreTvHomeRailFocus(state, keys, target, surface == r.surfaceKey,
                        visibleKeys = { visible }, reveal = { index ->
                            events += "reveal:$index"
                            state.requestScrollToItem(index)
                            visible = keys.drop(index).take(5)
                        }, request = { k ->
                            events += "focus:${r.key}:$k"; focus.record(r.surfaceKey, k); true
                        })
                } }
            }
        }
        var frame = 0L
        fun drain() = repeat(4) {
            runCurrent(); Snapshot.sendApplyNotifications(); runCurrent()
            clock.sendFrame(++frame * 16_666_667L); runCurrent()
        }
        try {
            drain(); assertEquals("home-service-status", preferred)
            home = HomeFeatureState(HomeStatus.Ready, "Home", "", listOf(a, b))
            focus.record(a.surfaceKey, "item-8")
            drain()
            assertEquals(a.surfaceKey, preferred)
            assertEquals(listOf("reveal:8", "focus:a:item-8"), events)
            val original = rails!![a.key]!!
            original.requestScrollToItem(7, 19); visible = (7..11).map { "item-$it" }; drain()
            homeVisible = false; drain() // Details disposes the Home/rail effects.
            homeVisible = true; drain()
            assertSame(original, mounted)
            assertEquals(7, original.firstVisibleItemIndex); assertEquals(19, original.firstVisibleItemScrollOffset)
            assertEquals(1, events.count { it.startsWith("reveal:") })
            assertEquals("focus:a:item-8", events.last())
            home = home.copy(rows = listOf(b)); visible = listOf("item-0", "item-1", "item-2"); drain()
            assertEquals(b.surfaceKey, preferred); assertEquals("focus:b:item-0", events.last())
        } finally { composition.dispose(); recomposer.close(); runCurrent() }
    }

    private class NoNodes : AbstractApplier<Unit>(Unit) {
        override fun insertTopDown(index: Int, instance: Unit) = Unit
        override fun insertBottomUp(index: Int, instance: Unit) = Unit
        override fun remove(index: Int, count: Int) = Unit
        override fun move(from: Int, to: Int, count: Int) = Unit
        override fun onClear() = Unit
    }
}
