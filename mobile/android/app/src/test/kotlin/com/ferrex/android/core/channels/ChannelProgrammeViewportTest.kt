package com.ferrex.android.core.channels

import com.ferrex.android.core.collections.CollectionMediaId
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ChannelProgrammeViewportTest {
    @Test fun scrollingHydratesLaterEpisodesWithoutReadingHiddenTurnsOrChangingPlayback() = runTest {
        val binding = channelBinding()
        val transport = FakeChannelTransport()
        val effects = RecordingChannelEffects()
        val store = MemoryChannelStore()
        val controller = ChannelController(transport, store, backgroundScope, { it == binding }, effects)
        controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        val original = controller.admittedState()
        val first = channelForecast(binding).turns.single()
        val forecast = channelForecast(binding).copy(turns = (1..40).map { index ->
            first.copy(preview_turn_key = "turn-$index", items = listOf(first.items.single().copy(
                media_id = CollectionMediaId("episode", java.util.UUID(0, index.toLong()).toString()),
                title = "Episode $index", canonical_media_key = CanonicalMediaKey.Episode("tmdb", 999, 2, index))))
        })
        val state = original.copy(forecast = forecast)
        val fence = ChannelFeatureFence(binding, state.scene)
        val base = channelBoardProgrammeMedia(state, null)
        assertEquals(listOf(state.board { _, _, _ -> null }!!.current!!.items.first().mediaId, forecast.turns.first().items.first().media_id), base)
        val visible = ChannelProgrammeViewport(fence, setOf("future:turn-31", "future:turn-32"))
        assertEquals(base + forecast.turns.drop(30).take(2).map { it.items.single().media_id }, channelBoardProgrammeMedia(state, visible))
        // A disposed board's viewport cannot hydrate the same channel after reentry or a grant change.
        assertEquals(base, channelBoardProgrammeMedia(state.copy(scene = state.scene.copy(generation = state.scene.generation + 1)), visible))
        assertEquals(base, channelBoardProgrammeMedia(state, visible.copy(fence = fence.copy(binding = channelBinding(login = "replacement")))))
        assertTrue(channelBoardProgrammeMedia(state.copy(scene = ChannelScene(99, ChannelSurface.Directory), selected = null), visible).isEmpty())
        assertEquals(original, controller.admittedState()); assertTrue(transport.mutations.isEmpty()); assertTrue(store.records.isEmpty()); assertTrue(effects.playback.isEmpty())
    }

    @Test fun disposedViewportCannotReplaceOrClearAReenteredBoardAndMissingSeriesIsNeverInvented() = runTest {
        val binding = channelBinding(); val transport = FakeChannelTransport()
        val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { it == binding }, RecordingChannelEffects())
        val runtime = object : ChannelRuntimeFeaturePort {
            override val changes = emptyFlow<Unit>()
            override fun readState() = ChannelRuntimeReadState(true)
            override suspend fun nextTurn(expected: ChannelPlaybackContext) = error("no playback")
            override suspend fun switchChannel(expected: ChannelPlaybackContext, target: ChannelSwitchTarget) = error("no playback")
            override fun retryRefusedLaunch(expected: ChannelPlaybackContext) = false
        }
        val sources = object : ChannelSourceReader {
            override suspend fun read(binding: ChannelBinding, query: ChannelSourceQuery, refresh: Boolean): ChannelResult<ChannelSourcePage> = error("no catalog read")
        }
        val adapter = ChannelFeatureAdapter(controller, sources, runtime, { _, _, _ -> null }, backgroundScope)
        controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        val old = adapter.snapshot().fence!!
        adapter.showProgrammeViewport(old, setOf("future:next"))
        controller.showDirectory(); controller.open(CH_CHANNEL); runCurrent()
        val next = adapter.snapshot().fence!!
        adapter.showProgrammeViewport(next, setOf("current"))
        adapter.showProgrammeViewport(old, emptySet()); adapter.showProgrammeViewport(old, setOf("future:next"))
        assertEquals(ChannelProgrammeViewport(next, setOf("current")), adapter.programmeViewport.value)
        val model = adapter.snapshot().board!!.board.current!!.items.single()
        assertNull(model.seriesTitle); assertEquals("Derek", model.title); assertEquals("S02 E04", model.episodeLabel)
        val blank = channelItemPresentation(binding, model.key, model.mediaId, model.title, null, null, null, 0, model.progressPolicy) { _, _, _ -> ChannelMediaIdentity("  ", null, null, null) }
        assertNull(blank.seriesTitle); assertNull(blank.episodeLabel)
        adapter.showProgrammeViewport(next, emptySet()); assertNull(adapter.programmeViewport.value)
        assertTrue(transport.mutations.isEmpty())
    }
}
