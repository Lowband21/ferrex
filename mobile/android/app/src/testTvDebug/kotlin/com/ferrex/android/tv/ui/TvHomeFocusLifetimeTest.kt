package com.ferrex.android.tv.ui

import android.app.Application
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.Snapshot
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.home.*
import com.ferrex.android.core.watch.*
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.tv.ui.channels.*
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

    @Test fun optedInAlbumRowsHaveFocusAndMixedRowsKeepEveryOccurrence() {
        val target = com.ferrex.connectivity.CatalogTarget("music", "album")
        val title = com.ferrex.connectivity.CatalogTitle(
            target, "music.release", "A release", 1L, true, null, "Artist", null,
        )
        fun slot(position: Int) = com.ferrex.connectivity.HomeCatalogSlot(position.toUShort(), title)
        val albums = row("albums", 0).copy(catalog = listOf(slot(0)))
        val home = HomeFeatureState(HomeStatus.Ready, "Home", "", listOf(row("first", 1), albums))
        assertEquals(albums.surfaceKey, tvHomePreferredSurface(home, albums.surfaceKey))
        val mixed = row("mixture", 1).copy(catalog = listOf(slot(0), slot(2)))
        val cards = tvHomePosterEntries(mixed)
        assertEquals(listOf("A release", "Movie 0", "A release"), cards.map { it.title })
        assertEquals(listOf(title, null, title), cards.map { it.placed })
        assertEquals("catalog/music/album", cards.first().stableKey)
        assertNotNull(cards[1].route)
        assertNull(cards.first().route)
        assertTrue(tvHomePosterEntries(albums.copy(catalog = listOf(slot(1)))).isEmpty())
    }

    @Test fun refreshAndConnectionIssuesCannotDisplaceTheFocusedShelf() {
        val first = row("first", 2)
        val focused = row("last", 3)
        val home = HomeFeatureState(HomeStatus.Loading, "Updating", "", listOf(first, focused))
        assertEquals(focused.surfaceKey, tvHomePreferredSurface(home, focused.surfaceKey))
        assertEquals(first.surfaceKey, tvHomePreferredSurface(home, "home-service-status"))
        assertEquals(first.surfaceKey, tvHomePreferredSurface(home, "home-connection"))
    }

    @Test fun aPlaceSavedOnARowHeaderLandsOnARenderedTargetAndCardlessRowsArePassive() {
        // Row headers took focus (info, See all) before See all became the rail's last card. A place
        // retained from then must land on a rendered target, never on a header with nothing to focus.
        val source = row("described", 2).copy(subtitle = "Available selections from this collection",
            destination = HomeRowDestination.Collection("described", "Described"))
        val home = HomeFeatureState(HomeStatus.Ready, "Home", "", listOf(row("first", 1), source))
        val retainedHeader = "${source.surfaceKey}:header"
        assertEquals(home.rows.first().surfaceKey, tvHomePreferredSurface(home, retainedHeader))
        assertEquals(source.surfaceKey, tvHomePreferredSurface(home, source.surfaceKey))
        // A row with no cards is passive, whatever its description or destination.
        val empty = source.copy(state = HomeRowState.Unavailable, items = emptyList())
        assertNull(tvHomePreferredSurface(home.copy(rows = listOf(empty)), empty.surfaceKey))
        // Channel status text is rendered by its own owner, not a phantom header.
        val channels = source.copy(kind = HomeRowKind.Channels)
        assertEquals(channels.surfaceKey, tvHomePreferredSurface(home.copy(rows = listOf(channels)), retainedHeader,
            additionalSurfaces = setOf(channels.surfaceKey)))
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
                val surface = tvHomePreferredSurface(home, focus.state.lastTarget("home")?.surface)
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

    /** Actual restoration effect: visible read-only cards cannot strand an offscreen admitted target. */
    @Test fun channelRailRevealsAdmittedOffscreenTargetPastNonActionableVisibleCards() = runTest {
        val ids = listOf("loading", "unavailable", "retained")
        val rail = LazyListState()
        var visibleRows by mutableStateOf(emptyList<String>())
        var attempt by mutableIntStateOf(0)
        var opens = 0
        var actions by mutableStateOf(mapOf("retained" to TvHomeChannelActions({ opens++ })))
        val events = mutableListOf<String>()
        val defaultEvents = mutableListOf<String>()
        val clock = BroadcastFrameClock()
        val recomposer = Recomposer(backgroundScope.coroutineContext)
        val composition = Composition(NoNodes(), recomposer)
        backgroundScope.launch(clock) { recomposer.runRecomposeAndApplyChanges() }
        composition.setContent {
            val binding = TvHomeChannelsRowBinding(attempt, ids, null, rail, actions, { true }, {})
            val keys = tvHomeChannelFocusKeys(binding)
            val visible = { visibleRows.flatMap { listOf("$it:open", "$it:play") } }
            RestoreTvHomeRailFocus(binding.ownerKey, keys, "retained:open", true,
                visibleKeys = visible, reveal = { index ->
                    val member = ids.indexOf(keys[index].substringBeforeLast(':'))
                    events += "reveal:$member"; rail.requestScrollToItem(member)
                }, request = { key ->
                    events += "focus:$key"; tvHomeActivateChannel(binding, key.substringBeforeLast(':'), false); true
                }, layoutReady = { visibleRows.isNotEmpty() })
            // An unchanged caller without an override still waits for an admitted visible key.
            RestoreTvHomeRailFocus("ordinary-default", listOf("retained:open"), "retained:open", true,
                visibleKeys = visible, reveal = { defaultEvents += "reveal:$it" },
                request = { defaultEvents += "focus:$it"; true })
        }
        var frame = 0L
        fun drain() = repeat(4) {
            runCurrent(); Snapshot.sendApplyNotifications(); runCurrent()
            clock.sendFrame(++frame * 16_666_667L); runCurrent()
        }
        try {
            drain(); assertTrue(events.isEmpty()) // No actual rail layout yet.
            visibleRows = ids.take(2); drain()
            assertEquals(listOf("reveal:2"), events)
            assertTrue(defaultEvents.isEmpty()); assertEquals(0, opens)
            visibleRows = listOf("retained"); drain()
            assertEquals(listOf("reveal:2", "focus:retained:open"), events)
            assertEquals(listOf("focus:retained:open"), defaultEvents); assertEquals(1, opens)
            visibleRows = ids.take(2); attempt++; drain()
            assertEquals("reveal:2", events.last())
            actions = emptyMap(); drain() // Revoking the retained action cancels the pending reveal/focus.
            visibleRows = listOf("retained"); drain()
            assertEquals(1, events.count { it.startsWith("focus:") }); assertEquals(1, opens)
        } finally { composition.dispose(); recomposer.close(); runCurrent() }
    }

    @Test fun savedAccountHeaderSurvivesHomeReadinessAndKeepsBodyViewportAnchors() = runTest {
        val original = TvHomeVisitRetention().apply {
            focus.record(TvHomeHeaderSurface, "account")
            scroll = androidx.compose.foundation.ScrollState(91)
            rails["a"] = LazyListState(7, 19)
        }
        val saver = TvHomeVisitRetention.saver("same-authority")
        val saveScope = object : androidx.compose.runtime.saveable.SaverScope { override fun canBeSaved(value: Any) = true }
        val saved = with(saver) { saveScope.save(original) }!!
        val recreated = saver.restore(saved)!!
        assertEquals(91, recreated.scroll.value)
        assertEquals(7, recreated.rails.getValue("a").firstVisibleItemIndex)
        assertEquals(19, recreated.rails.getValue("a").firstVisibleItemScrollOffset)
        assertNull(TvHomeVisitRetention.saver("another-authority").restore(saved))
        val loaded = HomeFeatureState(HomeStatus.Ready, "Home", "", listOf(row("a", 12)))
        val loading = HomeFeatureState(HomeStatus.Loading, "Loading", "", emptyList())
        val expected = recreated.focus.state.lastTarget("home")!!
        val requests = mutableListOf<String>()
        val attached = CompletableDeferred<Unit>()
        val pending = async(start = CoroutineStart.UNDISPATCHED) {
            requestTvHomeHeaderFocus(recreated.focus, expected, { tvHomeHeaderKeys(false) }, { true },
                { attached.await() }, { requests += it; true })
        }
        assertTrue(requests.isEmpty())
        for (state in listOf(loading, loaded, loaded.copy(rows = emptyList()))) {
            assertEquals(TvHomeHeaderSurface, tvHomePreferredSurface(state, expected.surface, headerAvailable = true))
        }
        attached.complete(Unit)
        assertTrue(pending.await())
        assertEquals(listOf("account"), requests)
        assertEquals(91, recreated.scroll.value)
        assertEquals(7, recreated.rails.getValue("a").firstVisibleItemIndex)
        assertEquals(loaded.rows.first().surfaceKey, tvHomePreferredSurface(loaded, null, headerAvailable = true))
        assertEquals(loaded.rows.first().surfaceKey, tvHomePreferredSurface(loaded, TvHomeHeaderSurface, headerAvailable = false))
    }

    @Test fun actualUserFocusOrHiddenHomeSupersedesAHeaderRequestWaitingForAttachment() = runTest {
        val focus = TvFocusRestorer("home")
        for (next in listOf(TvHomeHeaderSurface to "search", "row:a" to "item-8")) {
            focus.record(TvHomeHeaderSurface, "account")
            val expected = focus.state.lastTarget("home")!!
            val attached = CompletableDeferred<Unit>()
            val requests = mutableListOf<String>()
            val pending = async(start = CoroutineStart.UNDISPATCHED) {
                requestTvHomeHeaderFocus(focus, expected, { tvHomeHeaderKeys(true) }, { true },
                    { attached.await() }, { requests += it; true })
            }
            focus.record(next.first, next.second)
            attached.complete(Unit)
            assertFalse(pending.await())
            assertTrue(requests.isEmpty())
        }
        focus.record(TvHomeHeaderSurface, "account")
        assertFalse(requestTvHomeHeaderFocus(focus, focus.state.lastTarget("home")!!, { tvHomeHeaderKeys(true) },
            { false }, {}, { error("Hidden Home cannot request focus") }))
    }

    @Test fun incidentalHeaderFocusCannotDiscardEntryButNavigationCancelsItsRequest() = runTest {
        val visit = TvHomeVisitRetention()
        val focus = visit.focus.apply { record(TvHomeHeaderSurface, "account") }
        val expected = focus.state.lastTarget("home")!!
        val entry = focus.beginEntry().apply { expect(expected) }
        val attached = CompletableDeferred<Unit>()
        val requests = mutableListOf<String>()
        val pending = async(start = CoroutineStart.UNDISPATCHED) {
            requestTvHomeHeaderFocus(focus, expected, { tvHomeHeaderKeys(false) }, { true }, { attached.await() }, {
                requests += it; focus.record(TvHomeHeaderSurface, it); true
            })
        }
        focus.record(TvHomeHeaderSurface, "home") // Automatic entry observation, before the requested node attaches.
        assertEquals(expected, focus.restorationState.lastTarget("home"))
        val saver = TvHomeVisitRetention.saver("authority")
        val saveScope = object : androidx.compose.runtime.saveable.SaverScope { override fun canBeSaved(value: Any) = true }
        val saved = with(saver) { saveScope.save(visit) }!!
        assertEquals(expected, saver.restore(saved)!!.focus.state.lastTarget("home"))
        attached.complete(Unit)
        assertTrue(pending.await())
        assertFalse(entry.pending)
        assertEquals(listOf("account"), requests)
        focus.endEntry(entry)

        val next = focus.beginEntry().apply { expect(expected) }
        val later = CompletableDeferred<Unit>()
        val cancelled = async(start = CoroutineStart.UNDISPATCHED) {
            requestTvHomeHeaderFocus(focus, expected, { tvHomeHeaderKeys(false) }, { true }, { later.await() }, {
                error("Navigation superseded this entry")
            })
        }
        focus.cancelPendingFocusForNavigation()
        later.complete(Unit)
        assertFalse(cancelled.await())
        focus.endEntry(next)
    }

    @Test fun removedHeaderAvailabilityUsesTheExistingSafeHeaderFallback() = runTest {
        val focus = TvFocusRestorer("home").apply { record(TvHomeHeaderSurface, "channels") }
        val expected = focus.state.lastTarget("home")!!
        var available = tvHomeHeaderKeys(true)
        val attached = CompletableDeferred<Unit>()
        val requests = mutableListOf<String>()
        val pending = async(start = CoroutineStart.UNDISPATCHED) {
            requestTvHomeHeaderFocus(focus, expected, { available }, { true }, { attached.await() }, { requests += it; true })
        }
        available = tvHomeHeaderKeys(false)
        attached.complete(Unit)
        assertTrue(pending.await())
        assertEquals(listOf("home"), requests)
        assertFalse(requestTvHomeHeaderFocus(focus, expected, { emptyList() }, { true }, {}, { error("No available header") }))
    }

    private class NoNodes : AbstractApplier<Unit>(Unit) {
        override fun insertTopDown(index: Int, instance: Unit) = Unit
        override fun insertBottomUp(index: Int, instance: Unit) = Unit
        override fun remove(index: Int, count: Int) = Unit
        override fun move(from: Int, to: Int, count: Int) = Unit
        override fun onClear() = Unit
    }
}
