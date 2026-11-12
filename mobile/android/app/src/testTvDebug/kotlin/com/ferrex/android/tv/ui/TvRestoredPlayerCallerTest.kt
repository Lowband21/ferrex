@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.tv.ui

import android.app.Application
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModelStore
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.channels.CH_CHANNEL
import com.ferrex.android.core.companion.wire.PlaybackContext
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.connection.testSession
import com.ferrex.android.core.contentaccess.*
import com.ferrex.android.core.di.AndroidOrdinaryPlaybackRootTest
import com.ferrex.android.core.playback.receiver.rxContext
import com.ferrex.android.navigation.restorePlaybackCallerFrame
import com.ferrex.android.tv.navigation.TvShellNavigation
import com.ferrex.presentation.core.BackSource
import com.ferrex.presentation.core.NavDestination
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import kotlinx.coroutines.withContext
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class TvRestoredPlayerCallerTest {
    @Test fun pausedColdOrdinaryRestoreWithNoSavedShellReturnsToSearchDetailAndThenSearch() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val logical = (rxContext() as PlaybackContext.Ordinary).binding.mediaId.id.value
        val detail = MediaRouteArgs(BrowseMediaType.Movie, logical, CH_CHANNEL, BrowseSourceSurface.Search)
        val f = AndroidOrdinaryPlaybackRootTest.Fixture(backgroundScope, false, restore = true,
            restoreCaller = "Search", restoreFrame = detail.toRouteString())
        val owners = ViewModelStore()
        try {
            val sessions = MutableStateFlow<SignedInSession?>(testSession(f.endpoint.serverOrigin,
                CurrentUser(f.endpoint.accountId.value, "fixture"), loginGeneration = "login"))
            val authorities = MutableStateFlow(ContentAccessState(f.endpoint.serverOrigin, f.endpoint.accountId.value,
                ContentAccessSnapshot(f.endpoint.accountId.value, "server-id", 1, 1, listOf(CH_CHANNEL),
                    "2026-11-11T00:00:00Z", "2026-11-12T00:00:00Z"), 1))
            fun shell() = TvShellNavigation(SavedStateHandle(), sessions, authorities, { _, _ -> emptyList() })
                .also { owners.put("shell", it) }
            val original = shell(); runCurrent()
            original.navigation.selectDestination(NavDestination.SEARCH)
            assertTrue(original.navigation.openDetail(original.navigation.caller, detail))
            owners.clear() // No navigation SavedStateHandle is carried to the new shell.
            val restored = shell(); runCurrent()
            assertNull(restored.child)
            repeat(200) { if (f.root.restored.value == null) { withContext(Dispatchers.IO) { Thread.sleep(10) }; runCurrent() } }
            val place = requireNotNull(f.root.restored.value).second
            assertTrue(restored.navigation.restorePlaybackCallerFrame(place, requireNotNull(f.host.activeRoute)) { _, _ ->
                fail("Search caller must not select a library tab")
            })
            restored.navigation.stopPlayback = { f.host.finish() }
            restored.navigation.playbackInstalledHere()
            assertFalse(f.prepared.single().playWhenReady)
            assertEquals(42_000L, f.prepared.single().startPositionMs)
            assertEquals(1, f.begins.size)
            f.release.countDown()
            restored.back(BackSource.SYSTEM)
            assertNull(f.host.activeRoute)
            assertEquals(detail, (restored.child as TvHomeChild.Detail).route)
            assertEquals(NavDestination.SEARCH, restored.navigation.view.destination)
            restored.back(BackSource.SYSTEM)
            assertEquals(TvHomeChild.Search, restored.child)
            assertEquals(1, f.prepared.size)
            runCurrent()
        } finally {
            f.release.countDown(); owners.clear(); f.host.close(); f.server.shutdown(); f.placeFile.delete()
            Dispatchers.resetMain()
        }
    }
}
