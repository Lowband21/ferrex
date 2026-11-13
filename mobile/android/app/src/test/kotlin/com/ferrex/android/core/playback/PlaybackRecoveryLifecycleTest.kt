@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback

import androidx.media3.common.Player
import com.ferrex.android.core.api.*
import com.ferrex.android.core.browse.BrowseMediaType
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test

class PlaybackRecoveryLifecycleTest {
    private class Fake : SessionPlayer {
        override val media3: Player? = null
        override val positionMs = 42_000L
        override val durationMs = 100_000L
        override val playing = false
        override fun signals(nowMs: Long) = PlaybackFeedbackSignals(nowMs, rendered = true, wanted = false)
        var preparations = 0
        var releases = 0
        override fun prepare(playback: PreparedPlayback) { preparations++; assertFalse(playback.playWhenReady) }
        override fun listen(events: SessionPlayer.Events) {}
        override fun release() { releases++ }
    }
    @Test fun pausedPlayerSurvivesBackgroundAndSleepingLooperBeyondFormerExpiryUntilExplicitStop() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler); Dispatchers.setMain(dispatcher)
        val changes = MutableStateFlow(0)
        var now = 0L
        val fake = Fake()
        var committed = 0
        var allocations = 0
        val route = PlaybackRouteContract("file", "movie", BrowseMediaType.Movie, 42.0, false, "source")
        val host = PlaybackSessionHost({ BoundPlaybackSession(null, null, null, null, { true }, {}, {}, { _, _ -> committed++ },
            preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://example.test/media", 42_000, 60)) }) },
            changes, { allocations++; fake }, ownerScope = backgroundScope, clock = { now })
        var restoreCalls = 0
        val places = mutableListOf<PlaybackRouteContract?>()
        host.onPlaceChanged = { value, _, _, _ -> places += value }
        host.onRestoreRetained = { restoreCalls++ }
        try {
            assertTrue(host.launch(route, startPaused = true)); runCurrent()
            val launch = host.launchId
            val generation = host.nativeGeneration
            val attachment = requireNotNull(host.attach(host.launchId))
            host.visibilityChanged(false); host.detach(attachment)
            // Time in another app: the feedback loop keeps running beyond the old expiry.
            now = 31 * 60_000L
            advanceTimeBy(now); runCurrent()
            assertEquals(0, fake.releases)
            // Screen off can suspend the main looper. Elapsed time alone cannot retire the player.
            now += 8 * 60 * 60_000L
            host.visibilityChanged(true)
            assertNotNull(host.attach(launch))
            assertEquals(launch, host.launchId); assertEquals(generation, host.nativeGeneration)
            assertEquals(1, allocations); assertEquals(1, fake.preparations); assertEquals(0, fake.releases)
            assertEquals(route, host.activeRoute); assertFalse(host.hasRetainedPlace)
            assertTrue(host.state.value is PlaybackPlayerState.Ready)
            assertTrue(places.last() != null)
            assertEquals(0, committed); assertEquals(0, restoreCalls)
            host.stopImmediately()
            assertEquals(1, fake.releases); assertEquals(1, committed)
            assertNull(host.activeRoute); assertNull(places.last())
            assertEquals(PlaybackPlayerState.Idle, host.state.value)
        } finally { host.close(); Dispatchers.resetMain() }
    }

    @Test fun actualServiceLossStillReleasesPlayerAndRequestsSavedPlaceRecovery() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val changes = MutableStateFlow(0)
        val fake = Fake()
        val route = PlaybackRouteContract("file", "movie", BrowseMediaType.Movie, 42.0, false, "source")
        val host = PlaybackSessionHost({ BoundPlaybackSession(null, null, null, null, { true }, {}, {}, { _, _ -> },
            preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://example.test/media", 42_000, 60)) }) },
            changes, { fake }, ownerScope = backgroundScope)
        var restoreCalls = 0
        host.onRestoreRetained = { restoreCalls++ }
        try {
            assertTrue(host.launch(route, startPaused = true)); runCurrent()
            host.visibilityChanged(false)
            host.serviceDetached()
            assertEquals(1, fake.releases)
            assertEquals(route, host.activeRoute); assertTrue(host.hasRetainedPlace)
            host.visibilityChanged(true)
            assertEquals(1, restoreCalls)
            host.definiteAuthorityLoss = { PlaybackEndReason.AccountChanged }
            host.authorityChanged()
            assertNull(host.activeRoute); assertFalse(host.hasRetainedPlace)
            assertEquals(PlaybackPlayerState.Idle, host.state.value)
        } finally { host.close(); Dispatchers.resetMain() }
    }

    @Test fun authorityLapseRetainsPlayerUntilAffirmativeLossAndNeverFlushesUnderLostIdentity() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler); Dispatchers.setMain(dispatcher)
        val changes = MutableStateFlow(0)
        var current = true
        val fake = Fake()
        val route = PlaybackRouteContract("file", "movie", BrowseMediaType.Movie, 42.0, false, "source")
        val host = PlaybackSessionHost({ BoundPlaybackSession(null, null, null, null, { current }, {}, {}, { _, _ -> fail("No write after revocation") },
            preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://example.test/media", 42_000, 60)) }) },
            changes, { fake }, ownerScope = backgroundScope, clock = { 0 })
        var loss: PlaybackEndReason? = null
        host.definiteAuthorityLoss = { loss }
        try {
            host.launch(route, startPaused = true); runCurrent()
            current = false; changes.value++; runCurrent()
            assertEquals(route, host.activeRoute); assertEquals(0, fake.releases)
            current = true; changes.value++; runCurrent()
            assertNotNull(host.attach(host.launchId))
            current = false; loss = PlaybackEndReason.LibraryPermissionLost; changes.value++; runCurrent()
            assertNull(host.activeRoute); assertEquals(1, fake.releases)
        } finally { host.close(); Dispatchers.resetMain() }
    }
}
