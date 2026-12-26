@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import androidx.media3.common.Player
import org.junit.Assert.*
import org.junit.Test
import java.lang.reflect.Proxy

@org.junit.runner.RunWith(org.robolectric.RobolectricTestRunner::class)
@org.robolectric.annotation.Config(sdk = [35], application = android.app.Application::class)
class FencedQueueControlTest {
    @Test fun channelGuestsKeepLocalSettingsAndOnlySharedScreensOfferTransport() {
        val nativeCommands = Player.Commands.Builder().add(Player.COMMAND_PLAY_PAUSE)
            .add(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM).add(Player.COMMAND_SET_SPEED_AND_PITCH)
            .add(Player.COMMAND_SET_VOLUME).build()
        val source = Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { _, method, _ ->
            if (method.name == "getAvailableCommands") nativeCommands else null
        } as Player
        val routed = mutableListOf<PlaybackControl>()
        var controls = ChannelControls("turn", shared = false)
        val fenced = FencedPlaybackPlayer(source, { true }, { routed += it },
            queueEnabled = { true }, channelControls = { controls })
        assertFalse(fenced.isCommandAvailable(Player.COMMAND_PLAY_PAUSE))
        assertFalse(fenced.isCommandAvailable(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM))
        assertFalse(fenced.isCommandAvailable(Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM))
        assertTrue(fenced.isCommandAvailable(Player.COMMAND_SET_VOLUME))
        fenced.play(); fenced.seekTo(200); fenced.seekToNext(); fenced.setVolume(.5f)
        assertEquals(listOf(PlaybackControl.Volume(.5f)), routed)

        controls = ChannelControls("turn", shared = true, next = true)
        fenced.refreshQueueCommands()
        assertTrue(fenced.isCommandAvailable(Player.COMMAND_PLAY_PAUSE))
        assertTrue(fenced.isCommandAvailable(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM))
        assertTrue(fenced.isCommandAvailable(Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM))
        assertFalse(fenced.isCommandAvailable(Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM))
        assertFalse(fenced.isCommandAvailable(Player.COMMAND_SET_SPEED_AND_PITCH))
        fenced.pause(); fenced.seekTo(400); fenced.seekToPrevious(); fenced.seekToNext(); fenced.setPlaybackSpeed(2f)
        assertFalse(fenced.jumpToQueue("other"))
        assertEquals(listOf(PlaybackControl.Volume(.5f), PlaybackControl.SetPlaying(false),
            PlaybackControl.Seek(400), PlaybackControl.Next), routed)
    }

    @Test fun everyMedia3NextPreviousVariantAndJumpUsesTheSameFenceWithoutNativePlaylistMutation() {
        var current = true
        var enabled = true
        var nativeCalls = 0
        val source = Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { _, _, _ -> nativeCalls++; null } as Player
        val controls = mutableListOf<PlaybackControl>()
        val fenced = FencedPlaybackPlayer(source, { current }, { controls += it }, queueEnabled = { enabled })
        fenced.seekToNext(); fenced.seekToNextMediaItem(); fenced.seekToNextWindow(); fenced.next()
        fenced.seekToPrevious(); fenced.seekToPreviousMediaItem(); fenced.seekToPreviousWindow()
        assertTrue(fenced.jumpToQueue("episode-5"))
        assertEquals(listOf(PlaybackControl.Next, PlaybackControl.Next, PlaybackControl.Next, PlaybackControl.Next,
            PlaybackControl.Previous, PlaybackControl.Previous, PlaybackControl.Previous, PlaybackControl.QueueJump("episode-5")), controls)
        enabled = false
        fenced.seekToNextMediaItem(); fenced.seekToPreviousMediaItem()
        assertFalse(fenced.jumpToQueue("episode-6"))
        enabled = true; current = false
        fenced.seekToNextMediaItem(); fenced.seekToPreviousMediaItem()
        assertFalse(fenced.jumpToQueue("episode-7"))
        assertEquals(8, controls.size)
        assertEquals(0, nativeCalls)
    }
    @Test fun nativeSingleItemCommandsExposeOwnerNavigationAndNotifyWhenItsFenceChanges() {
        var current = true
        var previous = false
        val nativeCommands = Player.Commands.Builder().add(Player.COMMAND_PLAY_PAUSE).build()
        val source = Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { _, method, _ ->
            if (method.name == "getAvailableCommands") nativeCommands else null
        } as Player
        val routed = mutableListOf<PlaybackControl>()
        val fenced = FencedPlaybackPlayer(source, { current }, { routed += it },
            queueEnabled = { it == PlaybackControl.Next || previous })
        val seen = mutableListOf<Player.Commands>()
        fenced.addListener(object : Player.Listener {
            override fun onAvailableCommandsChanged(commands: Player.Commands) { seen += commands }
        })
        fenced.refreshQueueCommands()
        assertTrue(fenced.isCommandAvailable(Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM))
        assertFalse(fenced.isCommandAvailable(Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM))
        previous = true; fenced.refreshQueueCommands()
        assertTrue(seen.last().contains(Player.COMMAND_SEEK_TO_PREVIOUS))
        fenced.seekToPrevious(); fenced.seekToNext()
        assertEquals(listOf(PlaybackControl.Previous, PlaybackControl.Next), routed)
        current = false; fenced.refreshQueueCommands()
        assertFalse(seen.last().contains(Player.COMMAND_SEEK_TO_NEXT))
        fenced.seekToNext()
        assertEquals(2, routed.size)
        assertTrue(fenced.isCommandAvailable(Player.COMMAND_PLAY_PAUSE))
    }

}
