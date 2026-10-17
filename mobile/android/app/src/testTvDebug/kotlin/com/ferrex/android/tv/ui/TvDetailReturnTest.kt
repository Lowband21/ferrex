package com.ferrex.android.tv.ui

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.browse.MediaRouteArgs
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Test

@org.junit.runner.RunWith(org.robolectric.RobolectricTestRunner::class)
@org.robolectric.annotation.Config(manifest = org.robolectric.annotation.Config.NONE, application = android.app.Application::class, sdk = [28])
class TvDetailReturnTest {
    @Test fun nestedDetailsReturnThroughExactParentVisitsAndKeepPlaybackOrigin() {
        val origin = TvReturnTarget.Grid(HomeLibraryTab.Series)
        val series = TvHomeChild.Detail(MediaRouteArgs(BrowseMediaType.Series, "series", "library", BrowseSourceSurface.LibraryGrid), origin, "series-visit")
        val season = TvHomeChild.Detail(MediaRouteArgs(BrowseMediaType.Season, "season", "library", BrowseSourceSurface.LibraryGrid), TvReturnTarget.Detail(series), "season-visit")
        val episode = TvHomeChild.Detail(MediaRouteArgs(BrowseMediaType.Episode, "episode", "library", BrowseSourceSurface.LibraryGrid), TvReturnTarget.Detail(season), "episode-visit")
        assertSame(season, (episode.returnTo as TvReturnTarget.Detail).parent)
        assertSame(series, (season.returnTo as TvReturnTarget.Detail).parent)
        assertEquals(origin, episode.returnTo.rootTarget())
        val restored = decodeTvChild(encodeTvChild(episode)) as TvHomeChild.Detail
        assertEquals(episode, restored)
        val restoredSeason = (restored.returnTo as TvReturnTarget.Detail).parent
        assertEquals(season, restoredSeason)
        val visits = TvDetailVisitRetention()
        visits.focus[season.focusScope] = com.ferrex.android.tv.ui.foundation.TvFocusRestorer("detail:${season.focusScope}").apply { record("episodes", "episode-8") }
        visits.scroll[season.focusScope] = androidx.compose.foundation.ScrollState(420)
        visits.rails[season.focusScope] = mutableMapOf("episodes" to androidx.compose.foundation.lazy.LazyListState(7, 19))
        val saver = TvDetailVisitRetention.saver("viewer-authority")
        val saved = with(saver) { androidx.compose.runtime.saveable.SaverScope { true }.save(visits) }!!
        val viewport = saver.restore(saved)!!
        assertEquals(420, viewport.scroll.getValue(season.focusScope).value)
        assertEquals("episode-8", viewport.focus.getValue(season.focusScope).state.lastTarget("detail:${season.focusScope}")?.item)
        assertEquals(7, viewport.rails.getValue(season.focusScope).getValue("episodes").firstVisibleItemIndex)
        assertEquals(19, viewport.rails.getValue(season.focusScope).getValue("episodes").firstVisibleItemScrollOffset)
        org.junit.Assert.assertNull(TvDetailVisitRetention.saver("another-account").restore(saved))
        assertEquals("season-visit", (episode.returnTo as TvReturnTarget.Detail).parent.focusScope)
    }
    @Test fun recreatedRootViewportsKeepCardIdentityAndRejectAnotherAuthority() {
        val scope = androidx.compose.runtime.saveable.SaverScope { true }
        val home = TvHomeVisitRetention()
        home.focus.record("continue", "movie:9")
        home.scroll = androidx.compose.foundation.ScrollState(300)
        home.rails["continue"] = androidx.compose.foundation.lazy.LazyListState(5, 12)
        val homeSaver = TvHomeVisitRetention.saver("viewer")
        val savedHome = with(homeSaver) { scope.save(home) }!!
        val restoredHome = homeSaver.restore(savedHome)!!
        assertEquals(300, restoredHome.scroll.value)
        assertEquals("movie:9", restoredHome.focus.state.lastTarget(restoredHome.focus.screen)?.item)
        assertEquals(5, restoredHome.rails.getValue("continue").firstVisibleItemIndex)
        org.junit.Assert.assertNull(TvHomeVisitRetention.saver("different-viewer").restore(savedHome))

        val query = com.ferrex.android.tv.ui.foundation.TvBrowseQuery("Series", "library", "TitleAsc", "All")
        val gridIndex = TvBrowseGridIndex(emptyList())
        val browse = com.ferrex.android.tv.ui.foundation.TvBrowseLayoutRetention()
        val layout = browse.layout(query, com.ferrex.android.core.browse.BrowseViewMode.Posters, gridIndex)
        layout.focus.record("cards", "series:12")
        val saver = com.ferrex.android.tv.ui.foundation.TvBrowseLayoutRetention.saver("viewer")
        val saved = with(saver) { scope.save(browse) }!!
        val restored = saver.restore(saved)!!.layout(query, com.ferrex.android.core.browse.BrowseViewMode.Posters, gridIndex)
        assertEquals("series:12", restored.focus.state.lastTarget(restored.focus.screen)?.item)
        org.junit.Assert.assertNull(com.ferrex.android.tv.ui.foundation.TvBrowseLayoutRetention.saver("different-viewer").restore(saved))
    }

    @Test fun transientLoadingBackCannotReplaceSavedActionDuringRestoration() {
        val visits = TvDetailVisitRetention()
        val focus = com.ferrex.android.tv.ui.foundation.TvFocusRestorer("detail:episode")
        focus.record("actions", "play")
        val entry = focus.beginEntry()
        entry.expect(focus.state.lastTarget(focus.screen)!!)
        focus.record("back", "back")
        visits.focus["episode"] = focus
        val saver = TvDetailVisitRetention.saver("viewer")
        val saved = with(saver) { androidx.compose.runtime.saveable.SaverScope { true }.save(visits) }!!
        val restored = saver.restore(saved)!!.focus.getValue("episode")
        assertEquals("play", restored.state.lastTarget(restored.screen)?.item)
        focus.cancelPendingFocusForNavigation()
        val afterInput = with(saver) { androidx.compose.runtime.saveable.SaverScope { true }.save(visits) }!!
        assertEquals("back", saver.restore(afterInput)!!.focus.getValue("episode").state.lastTarget(focus.screen)?.item)
    }

}
