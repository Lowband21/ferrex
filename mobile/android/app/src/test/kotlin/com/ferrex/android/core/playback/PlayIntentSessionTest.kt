package com.ferrex.android.core.playback

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.presentation.core.EffectResult
import com.ferrex.presentation.core.Now
import com.ferrex.presentation.core.PlayIntentView
import com.ferrex.presentation.core.ProgressFact
import com.ferrex.presentation.core.ProgressRow
import com.ferrex.presentation.core.ReadFailure
import com.ferrex.presentation.core.Readiness
import com.ferrex.presentation.ffi.resolvingCopy
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The Android host of the Rust play-intent controller, gated with `CompletableDeferred` reads:
 * a late progress read after Back, an authority change or a newer Play never launches (S6), and a
 * current one launches the route at Rust's start (D2, D9).
 */
@OptIn(ExperimentalCoroutinesApi::class)
class PlayIntentSessionTest {
    private val first = "00000000-0000-4000-8000-000000000001"
    private val second = "00000000-0000-4000-8000-000000000002"
    private val ready = Readiness(networkActions = true, networkMessage = null, substrate = true)
    private val authorities = PlayIntentAuthority()
    private val signedIn = authorities.of("https://ferrex.test", "account-a", "session-1")

    /** A "Resume next" route: no position and not starting over, so the server's position decides. */
    private fun serverResume(id: String = first) = PlaybackRouteContract(
        targetMediaId = "file-$id", logicalMediaId = id, mediaType = BrowseMediaType.Episode,
        startPositionSeconds = null, startOver = false, sourceDetailRoute = "media/series/series-id",
    )

    private fun recorded(positionMs: Long, durationMs: Long?) =
        EffectResult.Progress(ProgressFact.Recorded(ProgressRow(positionMs.toULong(), durationMs?.toULong(), completed = false, pendingMutation = false)))

    private class Gated(scope: TestScope) {
        val reads = mutableListOf<Pair<String, CompletableDeferred<EffectResult>>>()
        val launched = mutableListOf<PlaybackRouteContract>()
        val refused = mutableListOf<String>()
        val session = PlayIntentSession(scope, readProgress = { id ->
            CompletableDeferred<EffectResult>().also { reads += id to it }.await()
        }, clock = { Now(1_000_000uL, 1_762_700_000_000L) })
    }

    private fun Gated.play(route: PlaybackRouteContract, readiness: Readiness = ready) =
        session.activate(route, signedIn, readiness, launch = { launched += it }, refuse = { refused += it })

    @Test
    fun lateProgressAfterBackNeverRevivesTheOldVisit() = runTest {
        val host = Gated(this)
        host.play(serverResume()); runCurrent()
        assertEquals(PlayIntentView.Resolving(resolvingCopy()), host.session.view)
        host.session.back()
        host.reads.single().second.complete(recorded(600_000, 1_500_000)); advanceUntilIdle()
        assertTrue(host.launched.isEmpty())
        assertEquals(PlayIntentView.Idle, host.session.view)
    }

    @Test
    fun lateProgressAfterAnAuthorityChangeIsDropped() = runTest {
        val host = Gated(this)
        host.play(serverResume()); runCurrent()
        host.session.authorityChanged(authorities.of("https://ferrex.test", "account-b", "session-2"))
        host.reads.single().second.complete(recorded(600_000, 1_500_000)); advanceUntilIdle()
        assertTrue(host.launched.isEmpty())
    }

    @Test
    fun aNewerPlaySupersedesTheOlderReadAndOnlyItLaunches() = runTest {
        val host = Gated(this)
        host.play(serverResume(first)); runCurrent()
        host.play(serverResume(second)); runCurrent()
        assertEquals(listOf(first, second), host.reads.map { it.first })
        host.reads[1].second.complete(recorded(90_000, 1_200_000)); advanceUntilIdle()
        host.reads[0].second.complete(recorded(600_000, 1_500_000)); advanceUntilIdle()
        assertEquals(listOf(second), host.launched.map { it.logicalMediaId })
        assertEquals(90_000L, host.launched.single().initialStartPositionMs)
    }

    @Test
    fun aCurrentReadStartsTheServerResumeRouteAtRustsDecision() = runTest {
        // Resume next used to start at 0 on the production path; the read now decides (D2, D9).
        for ((result, expected) in listOf(
            recorded(600_000, 1_500_000) to 600_000L,
            recorded(522_000, null) to 522_000L,
            recorded(10_000, 1_500_000) to 0L,
            recorded(1_500_000, 1_500_000) to 0L,
            EffectResult.ProgressFailed(ReadFailure.UNAVAILABLE) to 0L,
        )) {
            val host = Gated(this)
            host.play(serverResume()); runCurrent()
            host.reads.single().second.complete(result); advanceUntilIdle()
            val route = host.launched.single()
            assertEquals("$result", expected, route.initialStartPositionMs)
            assertEquals(false, route.startOver)
            assertEquals(serverResume().copy(startPositionSeconds = expected / 1000.0), route)
        }
    }

    @Test
    fun explicitAndStartOverRoutesLaunchUnchangedWithoutAnyRead() = runTest {
        val host = Gated(this)
        val explicit = serverResume().copy(startPositionSeconds = 12.25)
        val startOver = serverResume().copy(startOver = true)
        host.play(explicit); host.play(startOver); runCurrent()
        assertTrue(host.reads.isEmpty())
        assertEquals(listOf(explicit, startOver), host.launched)
        assertEquals(listOf(12_250L, 0L), host.launched.map { it.initialStartPositionMs })
    }

    @Test
    fun offlinePlayIsRefusedWithRustCopyBeforeAnyRead() = runTest {
        val host = Gated(this)
        host.play(serverResume(), ready.copy(networkActions = false)); runCurrent()
        host.play(serverResume(), ready.copy(networkActions = false)); runCurrent()
        assertTrue(host.reads.isEmpty())
        assertTrue(host.launched.isEmpty())
        assertEquals(listOf("Reconnect before starting playback.", "Reconnect before starting playback."), host.refused)
    }
}
