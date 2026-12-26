@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.*
import com.ferrex.android.ui.player.PlaybackSessionViewModel
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = android.app.Application::class)
class ChannelPlayerVisitLifetimeTest {
    @Test fun acknowledgedColdNextKeepsLockedVisitWithoutRetainingOldExecutableAuthorityAndNewVisitResetsIt() = runTest {
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        val f = ChannelRuntimeControllerBindingTest.Fixture(this, StandardTestDispatcher(testScheduler))
        val metadata = CompletableDeferred<Unit>()
        try {
            f.binding.controller.bind(channelBinding()); runCurrent(); f.binding.controller.open(CH_CHANNEL); runCurrent()
            assertTrue(f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))); runCurrent()
            val screen = PlaybackSessionViewModel(f.host)
            val oldContext = f.host.context
            val visit = screen.presentationVisit!!
            visit.orientationLocked = true
            f.routeReady = false
            f.resolveColdRoute = { metadata.await(); f.routeReady = true; true }
            f.events.ended(); runCurrent()
            assertNull("Actual cold-route preparation gap", f.host.activeRoute)
            assertNull("No outgoing executable authority retained for presentation", f.host.context)
            assertFalse(f.host.playbackAuthorityCurrent && f.host.context === oldContext)
            assertSame(visit, screen.presentationVisit); assertTrue(visit.orientationLocked)
            metadata.complete(Unit); runCurrent()
            assertEquals(2, f.preparations); assertNotNull(f.host.activeRoute)
            assertSame(visit, screen.presentationVisit); assertTrue(screen.presentationVisit!!.orientationLocked)
            f.host.finish(); runCurrent(); assertNull(screen.presentationVisit)
            launchOrdinary(f.host); runCurrent()
            assertNotSame(visit, screen.presentationVisit); assertFalse(screen.presentationVisit!!.orientationLocked)
        } finally { metadata.complete(Unit); f.close(); Dispatchers.resetMain() }
    }

    @Test fun BackDuringColdNextClosesThePresentationVisitAndLateMetadataCannotReopenIt() = runTest {
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        val f = ChannelRuntimeControllerBindingTest.Fixture(this, StandardTestDispatcher(testScheduler))
        val metadata = CompletableDeferred<Unit>()
        try {
            f.binding.controller.bind(channelBinding()); runCurrent(); f.binding.controller.open(CH_CHANNEL); runCurrent()
            assertTrue(f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))); runCurrent()
            val screen = PlaybackSessionViewModel(f.host)
            screen.presentationVisit!!.orientationLocked = true
            f.routeReady = false
            f.resolveColdRoute = { withContext(NonCancellable) { metadata.await() }; f.routeReady = true; true }
            f.events.ended(); runCurrent()
            assertNull(f.host.activeRoute); assertNotNull(screen.presentationVisit)
            var backs = 0
            screen.exitToCaller(f.host.launchId) { backs++ }
            assertEquals(1, backs); assertNull(screen.presentationVisit)
            metadata.complete(Unit); runCurrent()
            assertEquals(1, f.preparations); assertNull(f.host.activeRoute); assertNull(screen.presentationVisit)
        } finally { metadata.complete(Unit); f.close(); Dispatchers.resetMain() }
    }

    @Test fun authorityLossOrANewerPlayerVisitFencesLateColdRouteWork() = runTest {
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        try { for (replace in listOf(false, true)) {
            val f = ChannelRuntimeControllerBindingTest.Fixture(this, StandardTestDispatcher(testScheduler))
            val metadata = CompletableDeferred<Unit>()
            try {
                f.binding.controller.bind(channelBinding()); runCurrent(); f.binding.controller.open(CH_CHANNEL); runCurrent()
                assertTrue(f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))); runCurrent()
                val oldVisit = f.host.presentationVisit!!; oldVisit.orientationLocked = true
                f.routeReady = false
                f.resolveColdRoute = { withContext(NonCancellable) { metadata.await() }; f.routeReady = true; true }
                f.events.ended(); runCurrent(); assertNull(f.host.activeRoute)
                if (replace) { launchOrdinary(f.host); runCurrent() } else { f.authority = false; f.changes.value++ }
                val preparations = f.preparations; val replacementRoute = f.host.activeRoute
                metadata.complete(Unit); runCurrent()
                assertEquals(preparations, f.preparations); assertEquals(replacementRoute, f.host.activeRoute)
                if (replace) { assertNotSame(oldVisit, f.host.presentationVisit); assertFalse(f.host.presentationVisit!!.orientationLocked) }
                else assertNull(f.host.presentationVisit)
            } finally { metadata.complete(Unit); f.close(); runCurrent() }
        } } finally { Dispatchers.resetMain() }
    }

    @Test fun ordinaryItemReplacementKeepsTheSameOpenPlayerVisitAndExplicitCloseEndsIt() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val host = PlaybackSessionHost({ null }, kotlinx.coroutines.flow.MutableStateFlow(0), {
            object : SessionPlayer {
                override val media3: androidx.media3.common.Player? = null
                override val positionMs = 0L
                override val durationMs = 1000L
                override val playing = true
                override fun prepare(playback: PreparedPlayback) {}
                override fun listen(events: SessionPlayer.Events) {}
                override fun release() {}
            }
        }, ownerScope = backgroundScope)
        try {
            launchOrdinary(host); runCurrent()
            val visit = host.presentationVisit!!; visit.orientationLocked = true
            launchOrdinary(host); runCurrent()
            assertSame(visit, host.presentationVisit); assertTrue(host.presentationVisit!!.orientationLocked)
            host.finish(); assertNull(host.presentationVisit)
        } finally { host.close(); Dispatchers.resetMain() }
    }

    private fun launchOrdinary(host: PlaybackSessionHost) {
        val route = PlaybackRouteContract("ordinary", CH_MEDIA, BrowseMediaType.Episode, 0.0, false, "source")
        val bound = BoundPlaybackSession(null, null, null, null, { true }, {}, {}, { _, _ -> },
            preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://fixture.test/ordinary", 0, 60)) })
        assertTrue(host.launchReceived(BoundPlaybackTarget(route, bound), 0.0, false) is PlaybackAdmission.Ready)
    }
}
