package com.ferrex.android.tv.ui

import androidx.compose.foundation.lazy.LazyListState
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.home.*
import com.ferrex.android.tv.ui.channels.*
import org.junit.Assert.*
import org.junit.Test

class TvHomeChannelsBindingTest {
    @Test fun continueRowKeepsChannelIdentityAndDirectCurrentEpisodeBesideIt() {
        val current = ChannelHomeItemPresentation(CollectionMediaId("episode", CH_MEDIA), "Current episode", "Series", "S02 E04", null, CH_OCCURRENCE, CH_TURN, CH_SOURCE)
        val card = ChannelHomeCardPresentation(CH_CHANNEL, HomeChannelKindV1.Personal, "Following", 1,
            CH_SESSION, 2, HomeChannelServerStateV1.Personal(PersonalSessionStatus.Playing), null, 1, false,
            current, null, null, false)
        val presentation = ChannelHomePresentation(null, false, true, false, listOf(card), emptyList(), null, null)
        val route = com.ferrex.android.core.browse.MediaRouteArgs(com.ferrex.android.core.browse.BrowseMediaType.Episode, CH_MEDIA, null,
            com.ferrex.android.core.browse.BrowseSourceSurface.HomeContinueWatching)
        val media = com.ferrex.android.core.browse.LibraryMediaCard(CH_MEDIA, "Current episode", "Series", "", route, null, null, null)
        val ordinary = HomeFeatureCard(media, route, com.ferrex.android.core.watch.ContinueWatchingCard(CH_MEDIA, media.title, media.subtitle, "", null,
            com.ferrex.android.core.watch.ContinueWatchingProgressState.InProgress, null, route))
        val row = HomeFeatureRow("continue_watching", "Continue Watching", "", HomeRowKind.ContinueWatching, HomeRowState.Ready, listOf(ordinary))
        var plays = 0; var currentVisit = true
        val binding = TvHomeChannelsRowBinding("visit", listOf(CH_CHANNEL, CH_CHANNEL), presentation, LazyListState(),
            mapOf(CH_CHANNEL to TvHomeChannelActions({}, TvHomeChannelPlayAction("Resume", true) { plays++ })), { currentVisit }, {})
        val entries = tvHomeContinueEntries(row, binding)
        assertEquals(2, entries.size)
        assertEquals(CH_CHANNEL, entries[0].channelId); assertNull(entries[0].route)
        assertEquals("channel:$CH_CHANNEL", entries[0].stableKey)
        assertEquals("Resume channel", entries[0].actionLabel)
        assertNull(entries[1].channelId); assertEquals(route, entries[1].route)
        val changed = tvHomeContinueEntries(row, binding.copy(presentation = presentation.copy(cards = listOf(card.copy(current = current.copy(title = "Next episode"))))))
        assertEquals(entries[0].stableKey, changed[0].stableKey)
        tvHomeActivateChannel(binding, entries[0].channelId!!, true); assertEquals(1, plays)
        currentVisit = false; tvHomeActivateChannel(binding, entries[0].channelId!!, true); assertEquals(1, plays)
    }

    /** Summary facts cannot mint Play; selected order/window and captured visible action fence persist. */
    @Test fun admittedActionsAndSelectedWindowStaySeparateFromSummaryAndStaleForecast() {
        val next = ChannelHomeItemPresentation(CollectionMediaId("episode", CH_MEDIA), "Next", "Series", "S02 E04", null, null, null, null)
        val card = ChannelHomeCardPresentation(CH_CHANNEL, HomeChannelKindV1.Personal, "Following", 1,
            CH_SESSION, 2, HomeChannelServerStateV1.Personal(PersonalSessionStatus.Playing), null, 1, false,
            next.copy(title = "Current"), next, "preview", true)
        assertNull(tvHomeChannelNext(card, false))
        assertEquals(next.copy(occurrenceId = CH_OCCURRENCE, turnId = CH_TURN),
            tvHomeChannelNext(card.copy(nextPreview = next.copy(occurrenceId = CH_OCCURRENCE, turnId = CH_TURN)), true))
        val facts = ChannelHomePresentation(null, false, true, false, listOf(card), emptyList(), null, null)
        var current = true; var opened = 0; var played = 0
        val selected = listOf("selected-b", "selected-a")
        val binding = TvHomeChannelsRowBinding("original-visit", selected, facts, LazyListState(),
            mapOf("selected-b" to TvHomeChannelActions({ opened++ })), { current }, {})
        tvHomeActivateChannel(binding, CH_CHANNEL, true) // A summary alone is not selected membership or Play.
        tvHomeActivateChannel(binding, "selected-b", true)
        assertEquals(0, played)
        tvHomeActivateChannel(binding, "selected-b", false); assertEquals(1, opened)
        assertEquals(listOf("selected-b:open"), tvHomeChannelFocusKeys(binding))
        val admitted = binding.copy(presentation = null, actions = mapOf("selected-b" to
            TvHomeChannelActions({ opened++ }, TvHomeChannelPlayAction("Resume", true) { played++ })))
        tvHomeActivateChannel(admitted, "selected-b", true); assertEquals(1, played)
        current = false
        tvHomeActivateChannel(admitted, "selected-b", true); tvHomeActivateChannel(binding, "selected-b", false)
        assertEquals(1, played); assertEquals(1, opened); assertTrue(tvHomeChannelFocusKeys(admitted).isEmpty())
        assertEquals(listOf("selected-b", "selected-a"), tvHomeChannelVisibleIds(selected, listOf("not-selected", "selected-b", "selected-a")))
        val all = List(31) { "channel-$it" }; assertEquals(all.take(20), tvHomeChannelVisibleIds(all, all))
        assertEquals(selected, binding.channelIds) // No window truncation becomes the saved source list.
        val row = HomeFeatureRow("channels", "Channels", "", HomeRowKind.Collection, HomeRowState.Ready, emptyList())
        val home = HomeFeatureState(HomeStatus.Ready, "Home", "", listOf(row))
        assertEquals(row.surfaceKey, tvHomePreferredSurface(home, row.surfaceKey, false, false, setOf(row.surfaceKey)))
        assertNull(tvHomePreferredSurface(home, row.surfaceKey, false, false, emptySet()))
    }
}
