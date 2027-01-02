@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.di

import android.app.Application
import com.ferrex.android.core.remote.PartyPlayback
import com.ferrex.android.core.remote.WatchParty
import com.ferrex.remote.core.ClientFrame
import com.ferrex.remote.core.Intent
import com.ferrex.remote.core.PartyEvent
import com.ferrex.remote.core.PartyHealth
import com.ferrex.remote.core.PartyMedia
import com.ferrex.remote.core.PartyMember
import com.ferrex.remote.core.PartyRequest
import com.ferrex.remote.core.PartySnapshot
import com.ferrex.remote.core.PlaybackTimeline
import androidx.media3.common.Player
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.auth.AuthenticatedDeviceIdentity
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.companion.wire.CanonicalMediaKey
import com.ferrex.android.core.playback.*
import com.ferrex.android.core.playback.ordinary.*
import com.ferrex.android.core.playback.receiver.*
import com.ferrex.android.navigation.*
import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.browse.PhoneShellDestination
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.lang.reflect.Proxy
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class AndroidOrdinaryPlaybackRootTest {
    @Test fun receiverEnrollmentRetainsOriginalOwnerAcrossPendingHeartbeatWithoutAdmittingUnsettledMutations() = exercise(false)
    @Test fun lostHeartbeatReplyRetainsTheOriginalOwnerAndReadinessWaitsForOriginalRetry() = exercise(true)

    private fun exercise(lost: Boolean) = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val f = Fixture(backgroundScope, lost)
        var snapshots: ReceiverNativeSnapshotOwner? = null
        try {
            val owner = requireNotNull(f.root.receiverOwner(f.endpoint, false))
            val issued = (owner.begin(f.route) as OrdinaryStartResult.Issued).playback
            assertTrue(owner.launch(issued))
            runCurrent()
            assertEquals(OrdinaryJournalPhase.Installed, owner.state.value!!.phase)
            assertSame(owner, f.root.receiverOwner(f.endpoint, false))
            assertTrue(owner.hasInstalledContext(issued.context.issued))

            // A native Pause reports progress while the receiver is reenrolled in its new local epoch.
            f.events.paused(); runCurrent()
            withContext(Dispatchers.IO) { assertTrue(f.entered.await(5, TimeUnit.SECONDS)) }
            assertNotNull(owner.state.value!!.pending)
            val reenrolledOwner = f.root.receiverOwner(f.endpoint, false)
            assertSame("A transient reporter write must not detach the installed load's owner", owner, reenrolledOwner)
            assertFalse(requireNotNull(reenrolledOwner).hasInstalledContext(issued.context.issued))
            val projection = f.projection(reenrolledOwner, backgroundScope).also { snapshots = it }
            assertCapabilities(projection, false)
            val original = owner.state.value!!.pending
            f.release.countDown()
            repeat(100) {
                if (owner.state.value!!.pending?.let { !lost || !it.uncertain } == true) {
                    withContext(Dispatchers.IO) { Thread.sleep(10) }; runCurrent()
                }
            }
            if (lost) {
                assertTrue(owner.state.value!!.pending!!.uncertain)
                assertSame(owner, f.root.receiverOwner(f.endpoint, false))
                assertFalse(reenrolledOwner.hasInstalledContext(issued.context.issued))
                assertCapabilities(projection, false)
                val retried = owner.retryObservation(issued.operationId)
                assertTrue("Retry result: $retried; phase=${owner.state.value?.phase}; observed=${f.observations.size}", retried is ApiResult.Success)
            }
            assertNull(owner.state.value!!.pending)
            assertTrue(reenrolledOwner.hasInstalledContext(issued.context.issued))
            assertCapabilities(projection, true)
            assertEquals(if (lost) 2 else 1, f.observations.size)
            f.observations.forEach { assertEquals(original!!.body, it) }
            assertEquals(issued.context.issued, (f.host.context as ServiceIssuedPlaybackContext).issued)
            f.nativeCurrent = false
            assertNull(f.root.receiverOwner(f.endpoint, false))
            assertFalse(reenrolledOwner.hasInstalledContext(issued.context.issued))
            assertNull("A retired native authority cannot publish any receiver snapshot", projection.captureAllocation())
            assertNull(f.root.receiverOwner(f.endpoint.copy(deviceSessionId = rxId(91)), false))
        } finally {
            f.release.countDown(); snapshots?.close(); f.host.close(); f.server.shutdown(); Dispatchers.resetMain()
        }
    }

    @Test fun queueStartCompletesExactlyOnceAfterBackOrSameRouteReplacementDuringBegin() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        try {
            for (replace in listOf(false, true)) {
                val f = Fixture(backgroundScope, false)
                try {
                    f.release.countDown()
                    val owner = requireNotNull(f.root.receiverOwner(f.endpoint, false))
                    val issued = (owner.begin(f.route) as OrdinaryStartResult.Issued).playback
                    assertTrue(owner.launch(issued))
                    repeat(200) { runCurrent(); if (f.host.state.value !is PlaybackPlayerState.Ready) withContext(Dispatchers.IO) { Thread.sleep(5) } }
                    assertTrue("native state=${f.host.state.value}; owner=${owner.state.value}; prepared=${f.prepared}", f.host.state.value is PlaybackPlayerState.Ready)
                    val originalLaunch = f.host.launchId
                    f.blockBegin = true
                    val next = f.route.copy(logicalMediaId = rxId(96).value, targetMediaId = rxId(97).value)
                    val completion = CompletableDeferred<OrdinaryLaunchResult>()
                    var callbacks = 0
                    assertTrue(f.root.request(next,
                        callerCurrent = { f.host.launchId == originalLaunch && f.host.activeRoute == f.route },
                        completeWhenStale = true) { callbacks++; completion.complete(it) })
                    runCurrent()
                    repeat(200) { runCurrent(); if (f.beginEntered.count != 0L) withContext(Dispatchers.IO) { Thread.sleep(5) } }
                    assertEquals("successor Begin was dispatched", 0L, f.beginEntered.count)
                    if (replace) {
                        val native = BoundPlaybackSession(null, null, null, null, { true }, {}, {}, { _, _ -> },
                            preparationSource = PlaybackPreparationSource { ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(f.route, "https://example.test/stream", 0, 60)) })
                        assertTrue(f.host.launchReceived(BoundPlaybackTarget(f.route, native), f.route.startPositionSeconds ?: 0.0, true) is PlaybackAdmission.Ready)
                        assertEquals(f.route, f.host.activeRoute)
                        assertNotEquals(originalLaunch, f.host.launchId)
                    } else f.host.stopImmediately()
                    val retainedLaunch = f.host.launchId
                    f.beginRelease.countDown()
                    assertTrue(completion.await() is OrdinaryLaunchResult.Unavailable)
                    runCurrent()
                    assertEquals(1, callbacks)
                    assertEquals(retainedLaunch, f.host.launchId)
                    assertEquals(if (replace) f.route else null, f.host.activeRoute)
                    // The abandoned acknowledged viewing cannot reserve a later local Play.
                    f.blockBegin = false
                    val fresh = CompletableDeferred<OrdinaryLaunchResult>()
                    assertTrue(f.root.request(f.route, callerCurrent = { f.host.launchId == retainedLaunch },
                        completeWhenStale = true) { fresh.complete(it) })
                    assertEquals(OrdinaryLaunchResult.Started, fresh.await())
                } finally { f.beginRelease.countDown(); f.host.close(); f.server.shutdown() }
            }
        } finally { Dispatchers.resetMain() }
    }

    @Test fun refusedSuccessorRetiresEndedPlayerAndOnlyFreshSelectionCanStartIt() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val f = Fixture(backgroundScope,false,episode=true)
        try {
            f.release.countDown()
            val next = f.route.copy(targetMediaId=rxId(97).value,logicalMediaId=rxId(96).value,startOver=true,startPositionSeconds=0.0)
            val current = com.ferrex.presentation.core.QueueItem(f.route.logicalMediaId,f.route.logicalMediaId,"A1","S01 E01",null,100_000uL,0uL,false,false,true)
            val nextRow = current.copy(key=next.logicalMediaId,mediaId=next.logicalMediaId,title="A2")
            val queue = PlaybackQueueBinding(f.host, read = {
                PlaybackQueueSnapshot(com.ferrex.presentation.core.QueueFacts(com.ferrex.presentation.core.QueueSource.SERIES,"Series",
                    f.host.activeRoute?.logicalMediaId,2u,null,nextRow,false,upNext=null,channelNextTurn=false),
                    listOf(current,nextRow),mapOf(nextRow.key to next))
            }, start = { route,current,complete -> f.root.requestQueue(route,current,complete=complete) })
            f.queue=queue;f.host.queueBinding=queue
            val owner=requireNotNull(f.root.receiverOwner(f.endpoint,false))
            val issued=(owner.begin(f.route) as OrdinaryStartResult.Issued).playback
            assertTrue(owner.launch(issued)); settle { f.host.state.value is PlaybackPlayerState.Ready };queue.refresh()
            val retained=requireNotNull(f.host.screenPlayer)
            f.nextBeginFailures=1
            f.events.ended()
            settle { f.begins.size == 2 && f.host.activeRoute == null }
            assertEquals(OrdinaryJournalPhase.Closed, f.records[issued.operationId]!!.phase)
            retained.seekToNextMediaItem()
            runCurrent()
            assertNull(f.host.activeRoute)
            assertEquals(2, f.begins.size)

            val fresh = CompletableDeferred<OrdinaryLaunchResult>()
            assertTrue(f.root.request(next, callerCurrent = { true }) { fresh.complete(it) })
            assertEquals(OrdinaryLaunchResult.Started, fresh.await())
            settle { f.prepared.size == 2 }
            assertEquals(next, f.host.activeRoute)
            val starts = f.begins.map { connectedJson.decodeFromString<BeginOrdinaryViewingRequest>(it) }
            assertEquals(3, starts.size)
            assertEquals(3, starts.map { it.commandId }.distinct().size)
            assertEquals(starts[1].mediaId, starts[2].mediaId)
            assertEquals(1,f.observations.map { connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(it) }.count { it.terminal==OrdinaryTerminal.Eof })
            retained.seekToNextMediaItem();runCurrent();assertEquals(3,f.begins.size)
        } finally { f.host.close();f.server.shutdown();Dispatchers.resetMain() }
    }

    @Test fun rejectedIdentifiedEofRetiresOutputAndNeverRepeatsTheTerminal() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val f=Fixture(backgroundScope,false,episode=true)
        try {
            f.release.countDown()
            val owner=requireNotNull(f.root.receiverOwner(f.endpoint,false))
            val issued=(owner.begin(f.route) as OrdinaryStartResult.Issued).playback
            assertTrue(owner.launch(issued));settle { f.host.state.value is PlaybackPlayerState.Ready }
            f.observationStatus=400;f.events.ended()
            settle { f.host.activeRoute == null && f.records[issued.operationId]?.phase == OrdinaryJournalPhase.Rejected }
            val rejected = f.records.getValue(issued.operationId)
            assertEquals(OrdinaryTerminal.Eof, rejected.terminalIntent?.terminal)
            assertEquals(f.observations.single(), rejected.pending?.body)
            f.events.ended()
            runCurrent()
            assertEquals(1, f.observations.size)
            assertEquals(1, f.begins.size)
            assertNull(f.host.activeRoute)
        } finally { f.host.close();f.server.shutdown();Dispatchers.resetMain() }
    }

    @Test fun uncertainIdentifiedEofRetriesOnlyTheOriginalBodyWithoutAdvancingRetiredOutput() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val f=Fixture(backgroundScope,false,episode=true)
        try {
            f.release.countDown()
            val next=f.route.copy(targetMediaId=rxId(97).value,logicalMediaId=rxId(96).value,startOver=true,startPositionSeconds=0.0)
            f.installQueue(listOf(f.route,next))
            val owner=requireNotNull(f.root.receiverOwner(f.endpoint,false))
            val issued=(owner.begin(f.route) as OrdinaryStartResult.Issued).playback
            assertTrue(owner.launch(issued));settle {f.host.state.value is PlaybackPlayerState.Ready};f.queue!!.refresh()
            val retained=requireNotNull(f.host.screenPlayer)
            f.someoneWaits=false
            f.observationStatus=503
            f.events.ended()
            settleNow { f.records[issued.operationId]?.pending?.uncertain == true && f.host.activeRoute == null }
            val original = requireNotNull(f.records.getValue(issued.operationId).pending).body
            val request = connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(original)
            assertEquals(OrdinaryTerminal.Eof, request.terminal)
            f.events.ended()
            runCurrent()
            assertEquals(listOf(original), f.observations)
            f.observationStatus = 200
            assertTrue(owner.retryObservation(issued.operationId) is ApiResult.Success)
            retained.seekToNextMediaItem()
            runCurrent()
            assertEquals(listOf(original, original), f.observations)
            val closed = f.records.getValue(issued.operationId)
            assertEquals(OrdinaryJournalPhase.Closed, closed.phase)
            assertNull(closed.pending)
            assertEquals(request.commandId, closed.lastReceipt?.commandId)
            assertEquals(1, f.begins.size)
            assertEquals(1, f.prepared.size)
            assertNull(f.host.activeRoute)
        } finally {f.host.close();f.server.shutdown();Dispatchers.resetMain()}
    }

    private suspend fun TestScope.playing(f: Fixture, next: PlaybackRouteContract) {
        f.release.countDown()
        f.installQueue(listOf(f.route, next))
        val started = CompletableDeferred<OrdinaryLaunchResult>()
        assertTrue(f.root.request(f.route, callerCurrent = { true }) { started.complete(it) })
        assertEquals(OrdinaryLaunchResult.Started, started.await())
        settle { f.host.state.value is PlaybackPlayerState.Ready }
        f.queue!!.refresh()
    }
    private fun Fixture.second() = route.copy(targetMediaId = rxId(97).value, logicalMediaId = rxId(96).value, startOver = true, startPositionSeconds = 0.0)
    private fun Fixture.asked() = begins.map { connectedJson.decodeFromString<BeginOrdinaryViewingRequest>(it) }

    @Test fun theNextEpisodeFollowsWhenTheServerWasAwayAtTheEnd() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val f = Fixture(backgroundScope, false, episode = true)
        try {
            val next = f.second()
            playing(f, next)
            f.observationStatus = 503
            f.events.ended()
            settleNow { f.host.awaitsServer.value }
            assertEquals("The end stays on the screen", f.route, f.host.activeRoute)
            assertEquals(1, f.begins.size)
            f.observationStatus = 200
            settleInTime { f.host.activeRoute == next && f.prepared.size == 2 }
            assertFalse(f.host.awaitsServer.value)
            assertEquals("One end, however often it was sent", 1, f.observations.distinct().size)
            assertEquals(2, f.begins.size)
        } finally { f.host.close(); f.server.shutdown(); Dispatchers.resetMain() }
    }

    @Test fun theNextEpisodeFollowsWhenTheServerWasAwayAtItsStart() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        for (status in listOf(503, 502)) {
            val f = Fixture(backgroundScope, false, episode = true)
            try {
                val next = f.second()
                playing(f, next)
                f.nextBeginStatus = status
                f.nextBeginFailures = 3
                f.events.ended()
                settleNow { f.host.awaitsServer.value }
                assertEquals(f.route, f.host.activeRoute)
                settleInTime { f.host.activeRoute == next && f.prepared.size == 2 }
                assertFalse(f.host.awaitsServer.value)
                val starts = f.asked().filter { it.mediaId.id.value == next.logicalMediaId }
                assertEquals(4, starts.size)
                assertEquals("The same start each time", 1, starts.distinct().size)
            } finally { f.host.close(); f.server.shutdown() }
        }
        Dispatchers.resetMain()
    }

    @Test fun aStartThatTheServerItselfDoesNotTakeIsToldAtOnce() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        for (status in listOf(503, 500, 429)) {
            val f = Fixture(backgroundScope, false, episode = true)
            try {
                playing(f, f.second())
                f.answersItself = true
                f.nextBeginStatus = status
                f.nextBeginFailures = Int.MAX_VALUE
                f.events.ended()
                settleNow { f.begins.size == 2 && f.host.activeRoute == null }
                assertFalse(f.host.awaitsServer.value)
                advanceTimeBy(60_000); runCurrent()
                assertEquals(2, f.begins.size)
            } finally { f.host.close(); f.server.shutdown() }
        }
        Dispatchers.resetMain()
    }

    @Test fun anAttemptOnItsWayNeitherBlocksAnotherTitleNorComesBackOverIt() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val f = Fixture(backgroundScope, false, episode = true)
        try {
            val next = f.second()
            playing(f, next)
            f.nextBeginStatus = 503
            f.nextBeginFailures = 1
            assertTrue(f.root.request(next, callerCurrent = { true }, completeWhenStale = true) {})
            settleNow { f.host.awaitsServer.value }
            // The second attempt reaches the server, which takes its time.
            f.blockBegin = true
            settleInTime { f.beginEntered.count == 0L }
            val started = CompletableDeferred<OrdinaryLaunchResult>()
            assertTrue(f.root.request(f.route, callerCurrent = { true }) { started.complete(it) })
            runCurrent()
            assertFalse(started.isCompleted)
            f.beginRelease.countDown()
            assertEquals(OrdinaryLaunchResult.Started, started.await())
            settle { f.prepared.size == 2 }
            assertEquals(f.route, f.host.activeRoute)
            assertFalse(f.host.awaitsServer.value)
            advanceTimeBy(60_000); runCurrent()
            assertEquals(f.route, f.host.activeRoute)
            assertEquals(2, f.prepared.size)
            // It is no dead end for the title that was given up.
            val again = CompletableDeferred<OrdinaryLaunchResult>()
            assertTrue(f.root.request(next, callerCurrent = { true }) { again.complete(it) })
            assertEquals(OrdinaryLaunchResult.Started, again.await())
            settle { f.prepared.size == 3 }
            assertEquals(next, f.host.activeRoute)
        } finally { f.beginRelease.countDown(); f.host.close(); f.server.shutdown(); Dispatchers.resetMain() }
    }

    @Test fun aStartThatWaitsForTheServerGivesWayToAnotherTitle() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val f = Fixture(backgroundScope, false, episode = true)
        try {
            val next = f.second()
            playing(f, next)
            f.nextBeginStatus = 503
            f.nextBeginFailures = Int.MAX_VALUE
            var given = 0
            assertTrue(f.root.request(next, callerCurrent = { true }, completeWhenStale = true) { given++ })
            settleNow { f.host.awaitsServer.value }
            val started = CompletableDeferred<OrdinaryLaunchResult>()
            assertTrue(f.root.request(f.route, callerCurrent = { true }) { started.complete(it) })
            assertEquals(OrdinaryLaunchResult.Started, started.await())
            settle { f.prepared.size == 2 }
            assertEquals(f.route, f.host.activeRoute)
            assertFalse(f.host.awaitsServer.value)
            val waited = f.asked().count { it.mediaId.id.value == next.logicalMediaId }
            advanceTimeBy(60_000); runCurrent()
            assertEquals("Nobody waits for it any more", waited, f.asked().count { it.mediaId.id.value == next.logicalMediaId })
            assertEquals(f.route, f.host.activeRoute)
            assertTrue(given <= 1)
        } finally { f.host.close(); f.server.shutdown(); Dispatchers.resetMain() }
    }

    /** Whoever goes back leaves a start behind that the server has not decided. It is not in the way of the next one. */
    @Test fun aNextThatWasGivenUpKeepsNoLaterTitleFromPlaying() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        for (reported in listOf(false, true)) {
            val f = Fixture(backgroundScope, false, episode = true)
            try {
                playing(f, f.second())
                f.nextBeginStatus = 503
                f.nextBeginFailures = Int.MAX_VALUE
                assertTrue(f.host.dispatchControl(PlaybackControl.Next))
                settleNow { f.host.awaitsServer.value }
                if (reported) {
                    // The episode that still plays goes on telling its place.
                    f.playing = true
                    f.events.activity(); f.events.paused()
                    settleNow { f.records.values.any { it.lastReceipt != null } }
                }
                f.host.finish()
                advanceTimeBy(6_000); runCurrent()
                assertFalse(f.host.awaitsServer.value)
                f.nextBeginFailures = 0
                val third = f.route.copy(targetMediaId = rxId(99).value, logicalMediaId = rxId(98).value)
                val started = CompletableDeferred<OrdinaryLaunchResult>()
                assertTrue(f.root.request(third, callerCurrent = { true }) { started.complete(it) })
                settleInTime { started.isCompleted }
                assertEquals(OrdinaryLaunchResult.Started, started.await())
                assertEquals(third, f.host.activeRoute)
            } finally { f.host.close(); f.server.shutdown() }
        }
        Dispatchers.resetMain()
    }

    /** Somebody pressed Next in the credits, and those were over before the server could begin it. */
    @Test fun aNextFromBeforeTheEndStillFollowsAfterIt() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        for (confirmed in listOf(true, false)) {
            val f = Fixture(backgroundScope, false, episode = true)
            try {
                val next = f.second()
                playing(f, next)
                f.nextBeginStatus = 503
                f.nextBeginFailures = Int.MAX_VALUE
                assertTrue(f.host.dispatchControl(PlaybackControl.Next))
                settleNow { f.host.awaitsServer.value }
                if (!confirmed) f.observationStatus = 503
                f.events.ended()
                settleNow { if (confirmed) f.records.values.any { it.phase == OrdinaryJournalPhase.Closed } else f.observations.isNotEmpty() }
                runCurrent()
                assertEquals("The end stays on the screen", f.route, f.host.activeRoute)
                f.observationStatus = 200
                f.nextBeginFailures = 0
                settleInTime { f.host.activeRoute == next && f.prepared.size == 2 }
                assertFalse(f.host.awaitsServer.value)
                advanceTimeBy(30_000); runCurrent()
                assertEquals(next, f.host.activeRoute)
                assertEquals(2, f.prepared.size)
                assertEquals("The same start each time", 1,
                    f.asked().filter { it.mediaId.id.value == next.logicalMediaId }.distinct().size)
            } finally { f.host.close(); f.server.shutdown() }
        }
        Dispatchers.resetMain()
    }

    /** What plays loads from the same server, so it can run out of picture before the next title can begin. */
    @Test fun aNextOutlivesAnEpisodeThatHasToLoadAgain() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val f = Fixture(backgroundScope, false, episode = true)
        try {
            val next = f.second()
            playing(f, next)
            f.nextBeginStatus = 503
            f.nextBeginFailures = Int.MAX_VALUE
            assertTrue(f.host.dispatchControl(PlaybackControl.Next))
            settleNow { f.host.awaitsServer.value }
            val generation = f.host.nativeGeneration
            f.events.error(PlaybackFailure(PlaybackFailureKind.Unavailable, "It stopped"))
            runCurrent()
            assertTrue(f.host.state.value is PlaybackPlayerState.Error)
            val asked = f.begins.size
            settleInTime { f.begins.size > asked }
            f.host.retry(f.host.launchId)
            settle { f.prepared.size == 2 }
            assertNotEquals(generation, f.host.nativeGeneration)
            f.nextBeginFailures = 0
            settleInTime { f.host.activeRoute == next && f.prepared.size == 3 }
            assertFalse(f.host.awaitsServer.value)
        } finally { f.host.close(); f.server.shutdown(); Dispatchers.resetMain() }
    }

    /** Headphones that come off while a title waits do not let it begin aloud. What was before the wait says nothing. */
    @Test fun aTitleThatWaitedBeginsPausedOnceTheHeadphonesAreGone() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        for (gone in listOf(false, true)) {
            val f = Fixture(backgroundScope, false, episode = true)
            try {
                val next = f.second()
                playing(f, next)
                f.events.systemPaused()
                f.nextBeginStatus = 503
                f.nextBeginFailures = Int.MAX_VALUE
                assertTrue(f.root.request(next, callerCurrent = { true }) {})
                settleNow { f.host.awaitsServer.value }
                if (gone) f.host.hush()
                f.nextBeginFailures = 0
                settleInTime { f.prepared.size == 2 }
                assertEquals(next, f.host.activeRoute)
                assertEquals(!gone, f.prepared.last().playWhenReady)
            } finally { f.host.close(); f.server.shutdown() }
        }
        Dispatchers.resetMain()
    }

    /** Play on a page, and then another app. The title waits for its viewer and does not begin behind their back. */
    @Test fun aTitleFromAPageWaitsForWhoeverLeftTheApp() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        for (returns in listOf(true, false)) {
            val f = Fixture(backgroundScope, false, episode = true)
            try {
                val next = f.second()
                playing(f, next)
                f.nextBeginStatus = 503
                f.nextBeginFailures = Int.MAX_VALUE
                val heard = mutableListOf<OrdinaryLaunchResult>()
                assertTrue(f.root.request(next, callerCurrent = { true }, onPage = true) { heard += it })
                settleNow { f.host.awaitsServer.value }
                f.host.visibilityChanged(false)
                f.nextBeginFailures = 0
                settleInTime { f.records.values.count { it.binding != null } == 2 }
                val begun = f.begins.size
                advanceTimeBy(60_000); runCurrent()
                assertFalse(f.host.awaitsServer.value)
                assertEquals(f.route, f.host.activeRoute)
                assertEquals(1, f.prepared.size)
                if (!returns) {
                    f.slept = 120_000
                    advanceTimeBy(1_001); runCurrent()
                    assertEquals(listOf(OrdinaryLaunchResult.Unavailable()), heard)
                    assertEquals(1, f.prepared.size)
                }
                f.host.visibilityChanged(true)
                if (!returns) assertTrue(f.root.request(next, callerCurrent = { true }, onPage = true) { heard += it })
                settleInTime { f.prepared.size == 2 }
                assertEquals(next, f.host.activeRoute)
                assertEquals(OrdinaryLaunchResult.Started, heard.last())
                assertEquals("The same viewing", begun, f.begins.size)
            } finally { f.host.close(); f.server.shutdown() }
        }
        Dispatchers.resetMain()
    }

    /** Somebody pressed Play and the device fell asleep. Nothing begins by itself once it wakes up, whatever wakes it. */
    @Test fun aTitleThatWaitedWhileTheDeviceSleptDoesNotBegin() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        for (onItsWay in listOf(false, true)) for (byItself in listOf(false, true)) {
            val f = Fixture(backgroundScope, false, episode = true)
            try {
                val next = f.second()
                playing(f, next)
                f.nextBeginStatus = 503
                f.nextBeginFailures = if (onItsWay) 1 else Int.MAX_VALUE
                val heard = mutableListOf<OrdinaryLaunchResult>()
                assertTrue(f.root.request(next, callerCurrent = { true }, completeWhenStale = byItself) { heard += it })
                settleNow { f.host.awaitsServer.value }
                if (onItsWay) { f.blockBegin = true; settleInTime { f.beginEntered.count == 0L } }
                val asked = f.begins.size
                f.slept = 3_600_000
                f.nextBeginFailures = 0
                f.beginRelease.countDown()
                settleInTime { heard.isNotEmpty() }
                assertTrue(heard.single() is OrdinaryLaunchResult.Unavailable)
                assertFalse(f.host.awaitsServer.value)
                advanceTimeBy(30_000); runCurrent()
                assertEquals(f.route, f.host.activeRoute)
                assertEquals(1, f.prepared.size)
                assertEquals("Nobody waits for it any more", asked, f.begins.size)
                // Whoever is back can ask for it again.
                assertTrue(f.root.request(next, callerCurrent = { true }) { heard += it })
                settle { f.prepared.size == 2 }
                assertEquals(OrdinaryLaunchResult.Started, heard.last())
                assertEquals(next, f.host.activeRoute)
            } finally { f.beginRelease.countDown(); f.host.close(); f.server.shutdown() }
        }
        Dispatchers.resetMain()
    }

    @Test fun whatFollowsByItselfNeedsNoViewer() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val f = Fixture(backgroundScope, false, episode = true)
        try {
            val next = f.second()
            playing(f, next)
            f.nextBeginStatus = 503
            f.nextBeginFailures = 2
            f.host.visibilityChanged(false)
            f.events.ended()
            settleInTime { f.host.activeRoute == next && f.prepared.size == 2 }
            assertTrue(f.prepared.last().playWhenReady)
        } finally { f.host.close(); f.server.shutdown(); Dispatchers.resetMain() }
    }

    private suspend fun TestScope.settle(done: () -> Boolean) {
        repeat(400) { runCurrent();if(done()) return;withContext(Dispatchers.IO) {Thread.sleep(5)} }
        fail("Identified queue transition did not settle")
    }

    /** The virtual clock goes on slowly enough for the real server behind it to answer in time. */
    private fun TestScope.settleInTime(done: () -> Boolean) {
        repeat(400) { advanceTimeBy(250);runCurrent();if(done()) return;Thread.sleep(5) }
        fail("Identified queue transition did not settle")
    }

    /** Waits for the server while the virtual clock stands still, so that no automatic retry comes due. */
    private fun TestScope.settleNow(done: () -> Boolean) {
        repeat(400) { runCurrent();if(done()) return;Thread.sleep(5) }
        fail("Identified queue transition did not settle")
    }

    @Test fun remoteSeekAndPauseCannotReplayEndedOutputDuringEofOrItsSuccessorAdmission() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        try {
            for(phase in listOf("ack","begin")) for(seek in listOf(true,false)) {
                val f=Fixture(backgroundScope,false,episode=true)
                try {
                    val next=f.route.copy(targetMediaId=rxId(97).value,logicalMediaId=rxId(96).value,startOver=true,startPositionSeconds=0.0)
                    val adapter=f.adapter()
                    f.installQueue(listOf(f.route,next),adapter)
                    val owner=requireNotNull(f.root.receiverOwner(f.endpoint,false))
                    val issued=(owner.begin(f.route) as OrdinaryStartResult.Issued).playback
                    assertTrue(owner.launch(issued));settle { f.host.state.value is PlaybackPlayerState.Ready }
                    f.sample(adapter)
                    val session=requireNotNull(adapter.state.session)
                    f.queue!!.refresh()
                    if(phase=="begin") { f.release.countDown();f.blockBegin=true }
                    f.events.ended()
                    settle { if(phase=="ack") f.observations.size==1 else f.beginEntered.count==0L }
                    val before = f.host.localMutationSequence
                    val originalSeeks = f.seeks.toList()
                    val originalPlaying = f.playingRequests.toList()
                    val remote=rxId(150).value
                    val action=if(seek) com.ferrex.remote.core.Action.Seek(session.item.id,25_000_000u)
                        else com.ferrex.remote.core.Action.Pause
                    adapter.command(com.ferrex.remote.core.Command(remote,null,
                        com.ferrex.remote.core.CommandBody.Control(rxId(151).value,action)))
                    assertEquals("rejected wrong-session control",before,f.host.localMutationSequence)
                    adapter.command(com.ferrex.remote.core.Command(rxId(152).value,null,
                        com.ferrex.remote.core.CommandBody.Control(session.id,action)))
                    assertEquals("ended viewing cannot accept a new command during $phase", before, f.host.localMutationSequence)
                    assertEquals(originalSeeks, f.seeks)
                    assertEquals(originalPlaying, f.playingRequests)
                    f.release.countDown()
                    f.beginRelease.countDown()
                    settle { f.records[issued.operationId]?.phase == OrdinaryJournalPhase.Closed && f.prepared.size == 2 }
                    assertEquals(next, f.host.activeRoute)
                    assertEquals(2, f.begins.size)
                    assertNull(f.host.controlProblem.value)
                    assertEquals(1,f.observations.map {connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(it)}.count {it.terminal==OrdinaryTerminal.Eof})
                } finally { f.release.countDown();f.beginRelease.countDown();f.host.close();f.server.shutdown() }
            }
        } finally { Dispatchers.resetMain() }
    }

    @Test fun twoActualOrdinarySuccessorsKeepOptionalRemoteSessionAndIndependentPlayRemainsIndependent() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        try {
            for(remote in 0..2) {
                val f=Fixture(backgroundScope,false,episode=true)
                try {
                    f.release.countDown()
                    val routes=listOf(f.route,f.route.copy(targetMediaId=rxId(97).value,logicalMediaId=rxId(96).value,startOver=true,startPositionSeconds=0.0),
                        f.route.copy(targetMediaId=rxId(99).value,logicalMediaId=rxId(98).value,startOver=true,startPositionSeconds=0.0))
                    val adapter=if(remote>0) f.adapter() else null
                    f.installQueue(routes,adapter)
                    val started=CompletableDeferred<OrdinaryLaunchResult>()
                    assertTrue(f.root.request(f.route,callerCurrent={true}) {started.complete(it)})
                    assertEquals(OrdinaryLaunchResult.Started,started.await());settle { f.prepared.size==1 }
                    f.queue!!.refresh();adapter?.let { f.sample(it,withRoster=remote==2) }
                    val original=adapter?.state?.session
                    for(index in 1..2) {
                        f.events.ended();settle { f.host.activeRoute?.logicalMediaId==routes[index].logicalMediaId && f.prepared.size==index+1 }
                        f.queue!!.refresh();adapter?.let { f.sample(it,withRoster=remote==2) }
                        assertEquals(routes[index],f.host.activeRoute)
                        assertEquals(index+1,f.begins.size)
                        if(adapter!=null) {
                            val current=requireNotNull(adapter.state.session)
                            assertEquals(original!!.id,current.id);assertEquals(original.ownerRev,current.ownerRev)
                            assertEquals(routes[index].logicalMediaId,current.item.id)
                            assertEquals(routes.drop(index+1).map {it.logicalMediaId},current.queue.map {it.id})
                            if(remote==2) {
                                assertEquals(2,current.outputs.size)
                                assertTrue(current.outputs.any {it.role==com.ferrex.remote.core.Role.FOLLOWER})
                            }
                        }
                    }
                    assertEquals(2,f.observations.map {connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(it)}.count {it.terminal==OrdinaryTerminal.Eof})
                    val independent=CompletableDeferred<OrdinaryLaunchResult>()
                    assertTrue(f.root.request(f.route,callerCurrent={true}) {independent.complete(it)})
                    assertEquals(OrdinaryLaunchResult.Started,independent.await());settle {f.prepared.size==4};adapter?.let { f.sample(it,withRoster=remote==2) }
                    if(adapter!=null) assertNotEquals(original!!.id,adapter.state.session!!.id)
                } finally { f.host.close();f.server.shutdown() }
            }
        } finally { Dispatchers.resetMain() }
    }

    @Test fun stagedEofStorageFailureRetiresOnceAndRecoveryKeepsTheOriginalCommand() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        try {
            for(back in listOf(false,true)) {
                val f=Fixture(backgroundScope,false,episode=true)
                try {
                    f.release.countDown()
                    val next=f.route.copy(targetMediaId=rxId(97).value,logicalMediaId=rxId(96).value,startOver=true,startPositionSeconds=0.0)
                    f.installQueue(listOf(f.route,next))
                    val owner=requireNotNull(f.root.receiverOwner(f.endpoint,false))
                    val issued=(owner.begin(f.route) as OrdinaryStartResult.Issued).playback
                    assertTrue(owner.launch(issued));settle {f.host.state.value is PlaybackPlayerState.Ready};f.queue!!.refresh()
                    var notified=0;val notify=owner.onQueueEofFailed
                    owner.onQueueEofFailed={notified++;notify?.invoke(it)}
                    f.failedTerminalWrites=2
                    f.events.ended();runCurrent()
                    val original=requireNotNull(owner.state.value!!.terminalIntent).commandId
                    assertNull(f.host.activeRoute)
                    assertEquals(1, notified)
                    assertTrue(f.observations.isEmpty())
                    assertFalse(f.host.dispatchControl(PlaybackControl.Next))
                    if (back) {
                        f.host.stopImmediately()
                        f.failedTerminalWrites = 0
                    } else {
                        assertFalse(owner.retryObservation(issued.operationId) is ApiResult.Success)
                        assertEquals(original, owner.state.value!!.terminalIntent?.commandId)
                        assertTrue(f.observations.isEmpty())
                    }
                    assertTrue(owner.retryObservation(issued.operationId) is ApiResult.Success)
                    runCurrent()
                    val eof = connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(f.observations.single())
                    assertEquals(original, eof.commandId)
                    assertEquals(OrdinaryTerminal.Eof, eof.terminal)
                    assertEquals(1, notified)
                    assertEquals(1, f.begins.size)
                    assertNull(f.host.activeRoute)
                    val closed = f.records.getValue(issued.operationId)
                    assertEquals(OrdinaryJournalPhase.Closed, closed.phase)
                    assertEquals(original, closed.lastReceipt?.commandId)
                } finally {f.host.close();f.server.shutdown()}
            }
        } finally {Dispatchers.resetMain()}
    }

    @Test fun watchPartyUsesIdentifiedPausedStartAndARealEofWithoutAdvancingThePrivateQueue() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val f = Fixture(backgroundScope, false, episode = true)
        val sent = mutableListOf<ClientFrame.Intent>()
        val id = { java.util.UUID.randomUUID().toString() }
        val media = PartyMedia(f.route.logicalMediaId, f.route.targetMediaId, true, "Episode", null)
        val members = listOf(
            PartyMember(id(), "Host", "Desktop", PartyHealth.READY, true, false, false),
            PartyMember(id(), "Viewer", "Android", PartyHealth.LOADING, false, false, true),
        )
        val occurrence = id()
        val room = PartySnapshot(id(), media, com.ferrex.remote.core.PartyProgramme(occurrence, null, 1u, emptyList(), false), null, members, true, false,
            PlaybackTimeline(CH_CHANNEL, 0u, 43_000_000u, 0), 1u, 1u)
        val next = f.route.copy(targetMediaId = rxId(97).value, logicalMediaId = rxId(96).value)
        val playback = PartyPlayback({ selected ->
            f.root.awaitAdmission()
            listOf(f.route, next).single { it.logicalMediaId == selected.item }
        }, request = f.root::requestParty)
        val party = WatchParty(f.host, backgroundScope, { null }, { 0L }, playback,
            { sent.add(it as ClientFrame.Intent) }, f.adapter())
        f.host.onOrdinarySourceSelection = party::browse
        f.host.onNativePlaybackEnded = party::ended
        try {
            f.installQueue(listOf(f.route, next))
            party.welcome(CH_CHANNEL, 2u)
            party.join("ABC234")
            party.receive(PartyEvent.Joined(sent.single().id, room))
            settle { f.prepared.isNotEmpty() }
            assertTrue(party.active)
            assertNotNull(f.host.context as? ServiceIssuedPlaybackContext)
            assertFalse(f.prepared.single().playWhenReady)
            assertEquals(43_000L, f.prepared.single().startPositionMs)
            val issued = connectedJson.decodeFromString<BeginOrdinaryViewingRequest>(f.begins.single())
            assertEquals(f.binding.mediaId, issued.mediaId)
            f.queue!!.refresh()
            assertTrue(f.queue!!.state.value!!.canNext)
            f.events.ended()
            settle { f.observations.isNotEmpty() }
            assertTrue(party.active && party.state.value.browsing)
            val terminal = connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(f.observations.single())
            assertEquals(issued.commandId, terminal.binding.viewingId)
            assertEquals(OrdinaryTerminal.Eof, terminal.terminal)
            assertEquals(1, f.begins.size)
            assertEquals(PartyRequest.Finished(room.room, occurrence, room.revision), (sent.last().intent as Intent.Party).request)

            // The party replays the same episode before its earlier EOF
            // gets an HTTP receipt. Hold the new Begin while that receipt
            // arrives. It must not close the player or advance to private Next.
            f.blockBegin = true
            party.receive(PartyEvent.Changed(room.copy(programme = room.programme!!.copy(occurrence = id()),
                timeline = room.timeline.copy(positionUs = 0u, ratePpm = 1_000_000), sequence = 2u, revision = 2u)))
            settle { f.beginEntered.count == 0L }
            f.release.countDown()
            settle { f.records[issued.commandId]?.phase == OrdinaryJournalPhase.Closed }
            f.beginRelease.countDown()
            settle { f.prepared.size == 2 }
            assertEquals(2, f.begins.size)
            assertEquals(f.route.logicalMediaId, f.host.activeRoute?.logicalMediaId)
            assertEquals(0L, f.prepared.last().startPositionMs)
            assertFalse(f.prepared.last().playWhenReady)
            assertTrue(party.watching)

            // The host hands this screen control while the replay is still
            // installed. Replace it from the room without waiting for EOF.
            val promoted = requireNotNull(party.state.value.current).copy(code = "ABC234",
                members = members.map { it.copy(host = it.yours, canHost = true) }, sequence = 3u, revision = 3u)
            party.receive(PartyEvent.Changed(promoted))
            val previous = f.events
            val selected = media.copy(item = next.logicalMediaId, file = next.targetMediaId)
            party.choose(com.ferrex.remote.core.PartyChoice.Item(
                com.ferrex.remote.core.PartyTarget(selected.item, selected.file, true)), true)
            val choice = sent.last()
            assertTrue((choice.intent as Intent.Party).request is PartyRequest.Choose)
            party.receive(PartyEvent.Selected(choice.id))
            party.receive(PartyEvent.Changed(promoted.copy(media = selected, sequence = 4u, revision = 4u,
                programme = promoted.programme!!.copy(occurrence = id()))))
            settle { f.prepared.size == 3 }
            previous.ended()
            runCurrent()
            assertTrue(party.watching)
            assertNull(party.notice.value)
            assertEquals(3, f.begins.size)
            assertEquals(next.targetMediaId, f.host.activeRoute?.targetMediaId)
            assertFalse(sent.any { (it.intent as Intent.Party).request is PartyRequest.Leave })
        } finally {
            f.release.countDown()
            f.beginRelease.countDown()
            party.close()
            f.host.close()
            f.server.shutdown()
            Dispatchers.resetMain()
        }
    }

    @Test fun coldPlayerPlaceRestoresThroughFreshOrdinaryAdmissionPausedAtExactPosition() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val f = Fixture(backgroundScope, false, restore = true)
        try {
            repeat(200) {
                if (f.root.restored.value == null) { withContext(Dispatchers.IO) { Thread.sleep(10) }; runCurrent() }
            }
            val restored = requireNotNull(f.root.restored.value)
            assertEquals(f.host.launchId, restored.first)
            assertEquals(42_000L, restored.second.positionMs)
            assertEquals(f.route.sourceDetailRoute, restored.second.callerFrame)
            assertEquals(1, f.begins.size)
            assertEquals(1, f.prepared.size)
            assertEquals(42_000L, f.prepared.single().startPositionMs)
            assertFalse(f.prepared.single().playWhenReady)
            assertNotNull(f.host.context as? ServiceIssuedPlaybackContext)
            assertEquals(com.ferrex.android.ui.player.PlaybackReturnSurface.Search, f.host.returnSurface)
        } finally { f.release.countDown(); f.host.close(); f.server.shutdown(); f.placeFile.delete(); Dispatchers.resetMain() }
    }

    @Test fun systemRecentDiscoveryDoesNotStartAViewingAndAnExplicitPlayResumesItOnce() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val f = Fixture(backgroundScope, false, restore = true)
        f.root.visibilityChanged(false)
        try {
            settle { f.root.placeIdentity() != null }
            assertNull(f.root.recentForSystem { Triple(f.endpoint.serverOrigin, f.endpoint.accountId.value, "other-login") })
            val current = Triple(f.endpoint.serverOrigin, f.endpoint.accountId.value, "login")
            assertEquals(42_000L, f.root.recentForSystem { current }?.positionMs)
            assertTrue(f.begins.isEmpty())
            assertNull(f.host.activeRoute)

            val resumed = backgroundScope.async { f.root.resumeForSystem { true } }
            // Drive the owner without advancing its virtual deadline while the real HTTP worker responds.
            val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
            while ((!resumed.isCompleted || f.prepared.isEmpty()) && System.nanoTime() < deadline) {
                runCurrent()
                Thread.sleep(5)
            }
            assertTrue("system Play must complete", resumed.isCompleted)
            assertTrue("the saved viewing must be admitted", resumed.await())
            assertEquals(1, f.begins.size)
            assertEquals(42_000L, f.prepared.single().startPositionMs)
            assertTrue(f.prepared.single().playWhenReady)
            assertFalse(f.root.resumeForSystem { true })
            assertEquals(1, f.begins.size)
        } finally { f.release.countDown(); f.host.close(); f.server.shutdown(); f.placeFile.delete(); Dispatchers.resetMain() }
    }

    @Test fun savedPlayerFromPreviousLoginCannotReopenAfterSigningInAgainToSameAccount() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val f = Fixture(backgroundScope, false, restore = true, restoreLogin = "previous-login")
        try {
            repeat(100) { if (f.placeFile.exists()) { withContext(Dispatchers.IO) { Thread.sleep(10) }; runCurrent() } }
            assertNull(f.host.activeRoute)
            assertNull(f.root.restored.value)
            assertTrue(f.begins.isEmpty())
            assertNull(PlaybackPlaceStore(f.placeFile).read())
        } finally { f.host.close(); f.server.shutdown(); f.placeFile.delete(); Dispatchers.resetMain() }
    }

    @Test fun coldOrdinaryPlayerWithoutShellEnvelopeReturnsThroughRealNavigationToSavedLibraryAndTab() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        try {
            for (caller in listOf("Series", "Movies", "Search", "Collections", "Home")) {
                val scenarioScope = CoroutineScope(backgroundScope.coroutineContext + SupervisorJob(backgroundScope.coroutineContext[Job]))
                val f = Fixture(scenarioScope, false, restore = true, restoreCaller = caller, restoreFrame = "",
                    mediaType = if (caller == "Series") BrowseMediaType.Episode else BrowseMediaType.Movie)
                try {
                    repeat(200) { if (f.root.restored.value == null) { withContext(Dispatchers.IO) { Thread.sleep(10) }; runCurrent() } }
                    assertNotNull("$caller restore: begins=${f.begins.size}, prepared=${f.prepared.size}, " +
                        "route=${f.host.activeRoute}, place=${PlaybackPlaceStore(f.placeFile).read()}", f.root.restored.value)
                    val place = requireNotNull(f.root.restored.value).second
                    var envelope = PhoneShellRestoreEnvelope(RouteRestoreIdentity(f.endpoint.serverOrigin, f.endpoint.accountId.value, "login", "server-id"))
                    val navigation = boundNavigation()
                    val routes = PhoneRouteState({ envelope }, { envelope = it(envelope) }, navigation,
                        readPlayback = { f.host.activeRoute },
                        changePlayback = { selected -> if (selected == null) f.host.finish() else fail("Restored native player must not launch twice") },
                        playbackAlreadyInstalled = { f.host.activeRoute == it && f.host.context != null })
                    navigation.stopPlayback = { routes.stopPlayback() }
                    assertEquals(HomeLibraryTab.Movies, routes.selectedTab) // Fresh, no SavedStateHandle/envelope.
                    assertTrue(routes.restorePlayerCaller(place, requireNotNull(f.host.activeRoute)))
                    assertFalse(f.prepared.single().playWhenReady)
                    assertEquals(1, f.begins.size); assertEquals(1, f.prepared.size)
                    f.release.countDown()
                    navigation.back(com.ferrex.presentation.core.BackSource.SYSTEM)
                    assertNull(f.host.activeRoute)
                    val expected = when (caller) {
                        "Series", "Movies" -> PhoneShellDestination.Libraries
                        "Search" -> PhoneShellDestination.Search
                        "Collections" -> PhoneShellDestination.Collections
                        else -> PhoneShellDestination.Home
                    }
                    assertEquals(expected, routes.selectedDestination)
                    if (caller == "Series") {
                        assertEquals(HomeLibraryTab.Series, routes.selectedTab)
                        assertEquals(CH_CHANNEL, routes.selectedSeriesLibraryId)
                    } else if (caller == "Movies") {
                        assertEquals(HomeLibraryTab.Movies, routes.selectedTab)
                        assertEquals(CH_CHANNEL, routes.selectedMovieLibraryId)
                    } else {
                        assertNull(routes.selectedMovieLibraryId); assertNull(routes.selectedSeriesLibraryId)
                    }
                    runCurrent()
                } finally { f.release.countDown(); f.host.close(); f.server.shutdown(); f.placeFile.delete() }
            }
        } finally { Dispatchers.resetMain() }
    }

    private fun assertCapabilities(projection: ReceiverNativeSnapshotOwner, available: Boolean) {
        val snapshot = requireNotNull(projection.captureAllocation())
        assertEquals(RuntimeState.Paused, snapshot.state)
        assertEquals(available, ActionKind.PlaySelected in snapshot.capabilities.actions)
        assertEquals(available, ActionKind.Transfer in snapshot.capabilities.actions)
    }

    internal class Fixture(parent: CoroutineScope, private val lost: Boolean, restore: Boolean = false, restoreLogin: String = "login",
        restoreCaller: String = "Search", restoreFrame: String? = null, episode: Boolean = false,
        mediaType: BrowseMediaType = if (episode) BrowseMediaType.Episode else BrowseMediaType.Movie) {
        private val scope = CoroutineScope(parent.coroutineContext + SupervisorJob(parent.coroutineContext[Job]))
        /** How long the device was asleep. Its clock went on, and no pause in here did. */
        var slept = 0L
        val server = MockWebServer().apply { start() }
        val endpoint = rxEndpoint().copy(serverOrigin = server.url("/").toString().trimEnd('/'))
        val binding = (rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding.copy(revision = 7).let {
            if (mediaType == BrowseMediaType.Episode) it.copy(mediaId = it.mediaId.copy(kind = MediaId.Kind.Episode),
                canonicalMediaKey = com.ferrex.android.core.companion.wire.CanonicalMediaKey.Episode(CanonicalProvider.Tmdb,999,1,1)) else it
        }
        val route = PlaybackRouteContract(rxId(93).value, binding.mediaId.id.value, mediaType, 12.0, false,
            com.ferrex.android.core.browse.MediaRouteArgs(mediaType, binding.mediaId.id.value,
                CH_CHANNEL, com.ferrex.android.core.browse.BrowseSourceSurface.LibraryGrid).toRouteString())
        @Volatile var blockBegin = false
        val beginEntered = CountDownLatch(1)
        val beginRelease = CountDownLatch(1)
        @Volatile var nextBeginFailures = 0
        @Volatile var nextBeginStatus = 400
        /** An error comes from the server itself, and not from a proxy in front of one that is away. */
        @Volatile var answersItself = false
        var someoneWaits = true
        @Volatile var observationStatus = 200
        var queue: PlaybackQueueBinding? = null
        var failedTerminalWrites=0
        val records = mutableMapOf<WireUuid, OrdinaryViewingRecord>()

        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        val observations = java.util.concurrent.CopyOnWriteArrayList<String>()
        val begins = java.util.concurrent.CopyOnWriteArrayList<String>()
        val prepared = mutableListOf<com.ferrex.android.core.playback.PreparedPlayback>()
        val seeks=mutableListOf<Long>()
        val playingRequests=mutableListOf<Boolean>()
        val placeFile = java.io.File.createTempFile("ferrex-player-place", ".json").apply { delete() }
        var nativeCurrent = true
        var playing = false
        lateinit var events: SessionPlayer.Events
        val changes = MutableStateFlow(0)
        private val commands = Player.Commands.Builder().add(Player.COMMAND_PLAY_PAUSE).add(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM).build()
        private val player = Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { self, method, args ->
            when (method.name) {
                "getAvailableCommands" -> commands
                "isCommandAvailable" -> commands.contains(args!![0] as Int)
                "getPlaybackState" -> Player.STATE_READY
                "getPlaybackParameters" -> androidx.media3.common.PlaybackParameters.DEFAULT
                "seekTo" -> {seeks += args!![0] as Long;Unit}
                "setPlayWhenReady" -> {playingRequests += args!![0] as Boolean;Unit}
                "getCurrentPosition" -> 12000L
                "getDuration" -> 100000L
                "getVolume" -> 1f
                "getPlayWhenReady", "isPlaying" -> false
                "getPlayerError" -> null
                "hashCode" -> System.identityHashCode(self)
                "equals" -> self === args?.get(0)
                else -> null
            }
        } as Player
        val host = PlaybackSessionHost({ error("No legacy reporter") }, changes, {
            object : SessionPlayer {
                override val media3 = player
                override val positionMs = 12000L
                override val durationMs = 100000L
                override val playing get() = this@Fixture.playing
                override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) { prepared += playback }
                override fun listen(value: SessionPlayer.Events) { events = value }
                override fun release() {}
            }
        }, ownerScope = scope, clock = { System.nanoTime() / 1_000_000 + slept })
        val root: AndroidOrdinaryPlaybackRoot

        init {
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    if (request.path == "/api/v1/watch/viewings") {
                        val beginBody = request.body.readUtf8(); begins += beginBody
                        val requested = connectedJson.decodeFromString<BeginOrdinaryViewingRequest>(beginBody)
                        if (blockBegin) { beginEntered.countDown(); check(beginRelease.await(5, TimeUnit.SECONDS)) }
                        if (requested.mediaId != binding.mediaId && nextBeginFailures > 0) {
                            nextBeginFailures--
                            return MockResponse().setResponseCode(nextBeginStatus).setBody("""{"error":{"code":"fixture_next_refused"}}""")
                                .apply { if (answersItself) setHeader("X-Ferrex-Boot", "fixture") }
                        }
                        return reply(binding.copy(mediaId = requested.mediaId, viewingId = requested.commandId))
                    }

                    val body = request.body.readUtf8()
                    val observation = connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(body)
                    observations += body; entered.countDown(); check(release.await(5, TimeUnit.SECONDS))
                    if (lost && observations.size == 1) return MockResponse().setResponseCode(503).setBody("""{"error":{"code":"fixture_lost_reply"}}""")
                    if (observationStatus != 200) return MockResponse().setResponseCode(observationStatus).setBody("""{"error":{"code":"fixture_eof_refused"}}""")
                    return reply(OrdinaryViewingReceipt(observation.commandId, observation.binding.viewingId, observation.eventSequence,
                        observation.expectedViewingRevision + 1, 40, 41, false, observation.terminal != OrdinaryTerminal.Heartbeat))
                }
            }
            val channel = channelBinding(endpoint.serverOrigin)
            val httpBinding = CompanionHttpBinding(CompanionAuthority(endpoint.serverOrigin, endpoint.accountId.value, "login", "publication",
                endpoint.serverAuthSessionId.value, endpoint.deviceSessionId.value, endpoint.clientDeviceId.value), endpoint.serverOrigin, "fixture", { true })
            val authority = OrdinaryRootAuthority(AuthenticatedDeviceIdentity(endpoint.serverOrigin, endpoint.accountId.value, "login", "session",
                endpoint.serverAuthSessionId.value, endpoint.deviceSessionId.value, endpoint.clientDeviceId.value), channel,
                CompanionRootPublication(httpBinding, channel), endpoint)
            val channels = ChannelController(unused(), unused(), scope, { false }, unused())
            val store = object : OrdinaryViewingStore {
                override suspend fun read(scope: ReceiverEndpointIdentity, id: WireUuid) = records[id]
                override suspend fun write(record: OrdinaryViewingRecord) {
                    record.validate()
                    if(record.terminalIntent!=null && record.pending==null && failedTerminalWrites>0) {
                        failedTerminalWrites--;throw java.io.IOException("Injected EOF intent persistence failure")
                    }
                    records[record.operationId]=record
                }
            }
            val place = if (restore) PlaybackPlaceStore(placeFile).also { slot -> slot.write(PlaybackPlace(
                serverUrl = endpoint.serverOrigin, accountId = endpoint.accountId.value,
                route = PlaybackRoutePersistence.encode(route), positionMs = 42_000, paused = false,
                caller = restoreCaller, callerFrame = restoreFrame ?: route.sourceDetailRoute, loginGeneration = restoreLogin,
                callerLibraryId = CH_CHANNEL.takeIf { restoreCaller in listOf("Movies", "Series") })) } else null
            root = AndroidOrdinaryPlaybackRoot(host, channels, scope, changes, store, OkHttpClient(), { authority }, { true },
                { _, _, _ -> nativeCurrent }, { _, issued, position -> ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(
                    issued.route, "https://example.test/unused", position ?: issued.route.initialStartPositionMs, 60)) }, {}, { PlaybackAdmission.Ready(Unit) },
                placeStore = place, installEof = { owner, _ -> retain(owner) }, queueEof = { route -> queue?.ended(route) ?: false },
                queueWaits = { route -> someoneWaits && queue?.awaitsNext(route) == true })

            host.onPlaceChanged = root::retainPlace
            host.onRestoreRetained = root::restorePlace
        }
        fun installQueue(routes:List<PlaybackRouteContract>,adapter:com.ferrex.android.core.remote.RemoteAdapter?=null) {
            val rows=routes.mapIndexed { index,route -> com.ferrex.presentation.core.QueueItem(route.logicalMediaId,route.logicalMediaId,
                "Episode ${index+1}","S01 E${index+1}",null,100_000uL,0uL,false,false,true) }
            queue=PlaybackQueueBinding(host,read=read@ {
                val route=host.activeRoute ?: return@read null
                val index=routes.indexOfFirst {it.logicalMediaId==route.logicalMediaId}
                PlaybackQueueSnapshot(com.ferrex.presentation.core.QueueFacts(com.ferrex.presentation.core.QueueSource.SERIES,"Series",
                    route.logicalMediaId,rows.size.toUInt(),rows.getOrNull(index-1),rows.getOrNull(index+1),false,
                    upNext=null,channelNextTurn=false),rows,routes.associateBy {it.logicalMediaId})
            },start={target,current,complete ->
                val continuation=host.activeRoute?.let {adapter?.captureSeriesContinuation(host.launchId,it)}
                root.requestQueue(target,current,continuation,installed={next ->
                    queue!!.refresh()
                    adapter?.publishQueue(next,queue!!.upcomingMediaIds().map {com.ferrex.remote.core.Item(it,com.ferrex.remote.core.Kind.VIDEO)})
                },complete=complete)
            })
            host.queueBinding=queue
        }
        suspend fun sample(adapter:com.ferrex.android.core.remote.RemoteAdapter,withRoster:Boolean=false) {
            // Fresh native observations must have distinct monotonic timestamps;
            // Robolectric's device clock does not move when JVM IO waits finish.
            org.robolectric.shadows.ShadowSystemClock.advanceBy(java.time.Duration.ofMillis(1))
            adapter.sample(null)
            if(withRoster) {
                val session=requireNotNull(adapter.state.session)
                val own=com.ferrex.remote.core.DeviceKey(endpoint.accountId.value,endpoint.clientDeviceId.value)
                val follower=own.copy(clientDeviceId=rxId(95).value)
                fun device(key:com.ferrex.remote.core.DeviceKey,role:com.ferrex.remote.core.Role)=
                    com.ferrex.remote.core.Device(key,com.ferrex.remote.core.Presence.ONLINE,
                        com.ferrex.remote.core.Caps(true,false),adapter.state.copy(session=session.copy(role=role)),null,"desktop",null)
                org.robolectric.shadows.ShadowSystemClock.advanceBy(java.time.Duration.ofMillis(1))
                adapter.sample(com.ferrex.android.core.remote.RosterSnapshot(CH_CHANNEL,1u,
                    listOf(device(own,com.ferrex.remote.core.Role.LEADER),device(follower,com.ferrex.remote.core.Role.FOLLOWER))))
            }
        }
        fun adapter():com.ferrex.android.core.remote.RemoteAdapter {
            val boot=CH_CHANNEL
            val connection=com.ferrex.remote.core.RemoteContext("fixture",endpoint.accountId.value,1u,1u)
            val clock=com.ferrex.android.core.remote.RemoteClock(connection,boot).also {it.observe(0u,0u,0u,0)}
            return com.ferrex.android.core.remote.RemoteAdapter(host,scope,{clock},{connection},{boot},{1L},
                {PlaybackAdmission.Refused(PlaybackAdmissionFailure.TargetUnavailable)},{},{_,_->},
                com.ferrex.android.core.remote.deviceState("fixture",true,false,1_000_000u,null),
                sampleFacts={host.sampleOrdinaryPlayback()?.copy(rendered=true)}).also {
                    host.onOrdinarySourceSelection=it::localSelection
                    host.onOrdinaryDiscontinuity=it::discontinuity
                }
        }

        fun projection(owner: OrdinaryPlaybackOwner, scope: CoroutineScope): ReceiverNativeSnapshotOwner {
            val execution = rxScope().copy(endpoint = endpoint, controlEpoch = 1)
            val presence = ReceiverPresence(execution.incarnation, endpoint.deviceSessionId, endpoint.clientDeviceId, "fixture",
                ReceiverPlatform.AndroidPhone, 1, "2026-10-14T12:00:30Z", PresenceState.Fresh)
            val facts = ReceiverEnrollmentFacts(endpoint, presence, execution.controlEpoch, 1, null, "2026-10-14T12:00:00Z")
            host.receiverActualPositions.sampled(host.nativeGeneration, 12000, 100000)
            return ReceiverNativeSnapshotOwner(host, execution, facts, scope,
                idleOrdinaryStartAvailable = { owner.hasInstalledContext(host.context?.toReceiverWireContext()) },
                transferAvailable = owner::hasInstalledContext)
        }
        private fun retain(owner: OrdinaryPlaybackOwner) { root.retainReceiverInstallation(owner) }
        private inline fun <reified T> unused(): T = Proxy.newProxyInstance(T::class.java.classLoader, arrayOf(T::class.java)) { _, method, _ ->
            error("Unexpected channel dependency ${method.name}")
        } as T
        private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    }
}
