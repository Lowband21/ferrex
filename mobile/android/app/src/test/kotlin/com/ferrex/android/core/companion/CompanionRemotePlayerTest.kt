package com.ferrex.android.core.companion

import android.os.Looper
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import java.time.Duration

@UnstableApi
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28])
class CompanionRemotePlayerTest {
    private class Fixture(val next: CompanionNext? = null) {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        var now = 100L
        var complete: ((CompanionReceipt) -> Unit)? = null
        val sent = mutableListOf<CompanionOperation>()
        val controller = CompanionController(object : CompanionOperationTransport {
            override fun submit(operation: CompanionOperation, callback: (CompanionReceipt) -> Unit) { sent += operation; complete = callback }
            override fun readback(operation: CompanionOperation, callback: (CompanionReceipt) -> Unit) { complete = callback }
        }, { now })
        val authority = CompanionAuthority("https://server.test", "account", "login")
        val key = ReceiverKey("tv", "inc")
        val caps = setOf(CompanionCapability.Play, CompanionCapability.Pause, CompanionCapability.Seek) +
            if (next == CompanionNext.Item) setOf(CompanionCapability.NextItem, CompanionCapability.Volume) else emptySet()
        val target = CompanionTarget(key, "Living room", CompanionPlatform.AndroidTv, 1000, caps)
        val fence: CompanionReadFence
        val player: CompanionRemotePlayer
        init {
            controller.bindAuthority(authority); controller.publishTargets(controller.readFence()!!, listOf(target))
            fence = controller.chooseDestination(key)!!
            controller.publishSelection(fence, CompanionSelection(authority, target, "grant", 1, 1000, caps))
            controller.publishObservation(fence, CompanionObservation(key, 1, "session", 1, 1, "context", "Movie", status = CompanionPlaybackStatus.Playing,
                positionMillis = 20_000, durationMillis = 100_000, observedAtMillis = 90, freshUntilMillis = 500, capabilities = caps,
                next = next, volume = if (next == CompanionNext.Item) .45f else null,
                contextKind = if (next == CompanionNext.Item) CompanionContextKind.FiniteChannel else CompanionContextKind.OrdinaryEpisode))
            player = CompanionRemotePlayer(controller, scope, Looper.getMainLooper(), { now })
        }
        fun receipt(index: Int, status: CompanionOperationStatus) { complete!!(CompanionReceipt(sent[index].id, status)); idle() }
        fun idle() { shadowOf(Looper.getMainLooper()).idle() }
        fun close() { player.release(); scope.cancel() }
    }

    @Test fun semanticNextUsesTheReportedContextWithoutInventingAnotherPlaylistItem() {
        val f = Fixture(CompanionNext.Item)
        with(f) {
            try {
                assertEquals(1, player.mediaItemCount)
                assertFalse(player.availableCommands.contains(Player.COMMAND_SEEK_TO_NEXT))
                assertFalse(player.availableCommands.contains(Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM))
                assertEquals(CompanionCommand.Next(CompanionNext.Item), player.nextCommand())
                player.seekToNext()
                assertTrue(sent.isEmpty())
                assertTrue(player.request(CompanionCommand.Next(CompanionNext.Item)).isDone)
                assertEquals(CompanionCommand.Next(CompanionNext.Item), sent.single().command)
                assertEquals(20_000, player.currentPosition)
                assertEquals("Movie", player.currentMediaItem?.mediaMetadata?.title)
                receipt(0, CompanionOperationStatus.Accepted)
                assertNull(player.nextCommand())
                assertTrue(player.availableCommands.contains(Player.COMMAND_GET_VOLUME))
                assertFalse(player.availableCommands.contains(Player.COMMAND_SET_VOLUME))
                assertEquals(.45f, player.volume, 0f)
                assertEquals("Movie", player.currentMediaItem?.mediaMetadata?.title)
                assertTrue(controller.publishObservation(fence, controller.state.value.observation!!.copy(
                    sequence = 2, sessionId = "next-session", sessionRevision = 2, title = "Next actual item", positionMillis = 250,
                    causedByOperationId = sent.single().id)))
                idle()
                receipt(0, CompanionOperationStatus.Observed)
                assertEquals(250, player.currentPosition)
                assertEquals("Next actual item", player.currentMediaItem?.mediaMetadata?.title)
                assertEquals(1, sent.size)
            } finally { close() }
        }
    }

    @Test fun pendingPauseAndSeekNeverPublishRequestedStateAndReleaseNeverStopsReceiver() {
        val f = Fixture()
        with(f) {
            try {
                assertTrue(player.isPlaying); assertEquals(20_000, player.currentPosition)
                player.pause(); assertTrue(player.playWhenReady); assertEquals(20_000, player.currentPosition)
                receipt(0, CompanionOperationStatus.Accepted)
                assertTrue(player.isPlaying)
                controller.publishObservation(fence, controller.state.value.observation!!.copy(sequence = 2, status = CompanionPlaybackStatus.Paused, causedByOperationId = sent[0].id))
                receipt(0, CompanionOperationStatus.Observed)
                assertFalse(player.isPlaying)
                player.seekTo(40_000); assertEquals(20_000, player.currentPosition)
                receipt(1, CompanionOperationStatus.Unknown)
                assertEquals(20_000, player.currentPosition)
                assertFalse(player.availableCommands.contains(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM))
                player.release(); assertEquals(2, sent.size)
                assertEquals("Living room", controller.state.value.destination?.label)
            } finally { close() }
        }
    }

    @Test fun missingAcknowledgementDoesNotHideActualObservationOrAdvanceConfirmedPosition() {
        val f = Fixture()
        with(f) {
            val playingEvents = mutableListOf<Boolean>()
            player.addListener(object : Player.Listener {
                override fun onIsPlayingChanged(isPlaying: Boolean) { playingEvents += isPlaying }
            })
            try {
                // Media3's long overload advances a READY/playing position using its own clock.
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(2))
                assertTrue(player.isPlaying)
                assertEquals(20_000, player.currentPosition)
                player.pause()
                assertEquals(CompanionOperationStatus.Sending, controller.state.value.operation?.status)
                // Receiver facts arrive before any command callback. They must reach Player listeners.
                assertTrue(controller.publishObservation(fence, controller.state.value.observation!!.copy(
                    sequence = 2, status = CompanionPlaybackStatus.Paused, positionMillis = 22_000, causedByOperationId = sent[0].id)))
                idle()
                assertFalse(player.isPlaying)
                assertEquals(22_000, player.currentPosition)
                assertEquals(listOf(false), playingEvents)
                assertEquals(CompanionOperationStatus.Sending, controller.state.value.operation?.status)
                receipt(0, CompanionOperationStatus.Unknown)
                assertEquals(CompanionOperationStatus.Unknown, controller.state.value.operation?.status)
                assertFalse(player.availableCommands.contains(Player.COMMAND_PLAY_PAUSE))
                assertTrue(controller.publishObservation(fence, controller.state.value.observation!!.copy(
                    sequence = 3, positionMillis = 23_000)))
                idle()
                assertEquals(23_000, player.currentPosition)
                assertEquals(1, sent.size)
                controller.bindAuthority(null); idle()
                assertNull(player.currentMediaItem)
                assertFalse(player.isPlaying)
            } finally { close() }
        }
    }

    @Test fun currentCapabilityNarrowingAndEarlierObservationExpiryReachCachedPlayerState() {
        val f = Fixture()
        with(f) {
            try {
                assertTrue(player.availableCommands.contains(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM))
                assertTrue(controller.publishTargets(fence, listOf(target.copy(capabilities = caps - CompanionCapability.Seek))))
                idle()
                assertFalse(player.availableCommands.contains(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM))
                assertTrue(player.isPlaying)
                assertTrue(player.availableCommands.contains(Player.COMMAND_PLAY_PAUSE))
                // The selection/presence last until1000. This observation expires first at500.
                now = 500
                controller.expire(); idle()
                assertEquals(DestinationStatus.Selected, controller.state.value.destinationStatus)
                assertFalse(controller.state.value.observationFresh)
                assertFalse(player.isPlaying)
                assertEquals(Player.STATE_IDLE, player.playbackState)
                assertFalse(player.availableCommands.contains(Player.COMMAND_PLAY_PAUSE))
                assertEquals("Movie", player.currentMediaItem?.mediaMetadata?.title)
                assertEquals(20_000, player.currentPosition)
                assertTrue(sent.isEmpty())
            } finally { close() }
        }
    }
}
