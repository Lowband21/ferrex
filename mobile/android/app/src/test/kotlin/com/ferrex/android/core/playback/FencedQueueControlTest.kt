@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import androidx.media3.common.Player
import org.junit.Assert.*
import org.junit.Test
import java.lang.reflect.Proxy

class FencedQueueControlTest {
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
}
