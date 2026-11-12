package com.ferrex.android.tv.ui

import android.app.Application
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.Snapshot
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.tvfocus.TvDetailFocusPolicy
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.ui.detail.DetailPrimitivePresenter
import com.ferrex.android.ui.detail.DetailSurfaceInteractionMode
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
class TvDetailFocusLifetimeTest {
    private fun page(): DetailPageModel {
        val art = DetailPageArt(DetailArtRole.Still, "Episode", null, DetailImageState.Pending("Episode", false))
        val rail = DetailRail("episodes", DetailRailKind.Episodes, "Episodes", DetailRailState.Available,
            DetailRailCardKind.Still, DetailRailActivationPolicy.Navigate, List(12) { i ->
                DetailRailItem("episode-$i", "Episode $i", null, null, null, art,
                    MediaRouteArgs(BrowseMediaType.Episode, "episode-$i", "library", BrowseSourceSurface.LibraryGrid))
            })
        return DetailPageModel("series", DetailPageKind.Series, null, "Series", null, null, DetailHero(art, null),
            emptyList(), emptyList(), null, emptyList(), DetailRecoveryState(null, emptyList()), listOf(rail),
            imagePrefetch = DetailImagePrefetchPlan(emptySet(), 12, 24))
    }

    @Test fun removedWatchRecoveryShelfCannotOwnReturnFocus() {
        val loaded = page().copy(
            watchState = DetailWatchState("movie", "Movie watch state", DetailWatchStateKind.Unknown, 0f, false, "Watch progress unavailable."),
            actions = listOf(
                DetailPageAction(DetailPageActionKind.Play, "Play", DetailActionRole.Primary),
                DetailPageAction(DetailPageActionKind.RetryWatch, "Retry watch state", DetailActionRole.Retry),
            ),
            recovery = DetailRecoveryState(null, listOf(
                DetailPageAction(DetailPageActionKind.Back, "Back", DetailActionRole.Back),
                DetailPageAction(DetailPageActionKind.RetryCache, "Retry cache sync", DetailActionRole.Retry),
            )),
        )
        val presentation = DetailPrimitivePresenter.stage(loaded, DetailSurfaceInteractionMode.TvDpad)
        val watch = presentation.slabs.single()
        assertTrue(watch.actions.isEmpty())
        val retained = TvFocusRestorer("detail:original-visit")
        retained.record(TvDetailFocusPolicy.recoverySurface(watch.testTag), "retry-cache")
        assertEquals(TvDetailFocusPolicy.SURFACE_ACTIONS,
            tvDetailPreferredSurface(loaded, presentation, retained.restorationState.lastTarget(retained.screen)?.surface, false))

        retained.record(TvDetailFocusPolicy.SURFACE_ACTIONS, presentation.actionShelf.actions.first().key)
        assertEquals(TvDetailFocusPolicy.SURFACE_ACTIONS,
            tvDetailPreferredSurface(loaded, presentation, retained.restorationState.lastTarget(retained.screen)?.surface, false))
    }

    /** Production selection and shared effect through actual disposal/remount; no synthetic Back request. */
    @Test fun offscreenEpisodeReturnsAtItsOffsetAndVanishedTargetsFallBackToBack() = runTest {
        var page by mutableStateOf(page())
        var detailVisible by mutableStateOf(true)
        var connection by mutableStateOf(true)
        val focus = TvFocusRestorer("detail:original-visit")
        val surface = TvDetailFocusPolicy.railSurface("episodes")
        val initialKeys = DetailPrimitivePresenter.stage(page, DetailSurfaceInteractionMode.TvDpad).rails.single().items.map { it.renderKey }
        focus.record(surface, initialKeys[8])
        var visible by mutableStateOf(initialKeys.take(3))
        var rails: MutableMap<String, LazyListState>? = null
        var mounted: LazyListState? = null
        var preferred: String? = null
        val events = mutableListOf<String>()
        val clock = BroadcastFrameClock()
        val recomposer = Recomposer(backgroundScope.coroutineContext)
        val composition = Composition(NoNodes(), recomposer)
        backgroundScope.launch(clock) { recomposer.runRecomposeAndApplyChanges() }
        composition.setContent {
            val retained = rememberTvHomeRailStates("same-authority-and-visit")
            SideEffect { rails = retained }
            if (detailVisible) {
                val presentation = remember(page) { DetailPrimitivePresenter.stage(page, DetailSurfaceInteractionMode.TvDpad) }
                val selected = tvDetailPreferredSurface(page, presentation, focus.state.lastTarget(focus.screen)?.surface, connection)
                SideEffect { preferred = selected; mounted = null }
                page.rails.zip(presentation.rails).forEach { (rail, rendered) -> key(rail.stableKey) {
                    val state = retained.getOrPut(rail.stableKey) { LazyListState() }
                    val keys = rendered.items.map { it.renderKey }
                    val target = keys.firstOrNull()?.let { focus.restoreItem(surface, keys, it) }
                    SideEffect { if (selected == surface) mounted = state }
                    RestoreTvHomeRailFocus(state, keys, target, selected == surface,
                        visibleKeys = { visible }, reveal = { index ->
                            events += "reveal:$index"; state.requestScrollToItem(index); visible = keys.drop(index).take(3)
                        }, request = { key -> events += "focus:$key"; focus.record(surface, key); true })
                } }
            }
        }
        var frame = 0L
        fun drain() = repeat(4) { runCurrent(); Snapshot.sendApplyNotifications(); runCurrent(); clock.sendFrame(++frame * 16_666_667L); runCurrent() }
        try {
            drain(); assertEquals(surface, preferred); assertEquals(listOf("reveal:8", "focus:${initialKeys[8]}"), events)
            val original = rails!!["episodes"]!!
            original.requestScrollToItem(7, 19); visible = initialKeys.drop(7).take(3); drain()
            detailVisible = false; drain() // Existing playback host disposes the Details body.
            detailVisible = true; drain()
            assertSame(original, mounted); assertEquals(7, original.firstVisibleItemIndex); assertEquals(19, original.firstVisibleItemScrollOffset)
            assertEquals(1, events.count { it.startsWith("reveal:") }); assertEquals("focus:${initialKeys[8]}", events.last())
            page = page.copy(rails = emptyList()); drain(); assertEquals(TvDetailFocusPolicy.SURFACE_BACK, preferred)
            focus.record(TvDetailFocusPolicy.SURFACE_CONNECTION, "retry-connection"); connection = false
            page = page.copy(actions = listOf(DetailPageAction(DetailPageActionKind.Play, "Play", DetailActionRole.Primary, false, "Unavailable")))
            drain(); assertEquals(TvDetailFocusPolicy.SURFACE_BACK, preferred)
            focus.record(TvDetailFocusPolicy.SURFACE_ACTIONS, "back")
            page = page.copy(actions = listOf(DetailPageAction(DetailPageActionKind.Back, "Back", DetailActionRole.Back)))
            drain(); assertEquals(TvDetailFocusPolicy.SURFACE_BACK, preferred)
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
