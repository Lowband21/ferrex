@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.app.Application
import android.os.Looper
import android.view.ContextThemeWrapper
import android.view.View
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.common.SimpleBasePlayer
import androidx.media3.ui.R as Media3R
import com.ferrex.android.ui.player.PhoneBufferingIndicator
import com.ferrex.android.ui.player.PhonePlayerView
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class PhoneBufferingIndicatorTest {
    private class NativePlayer : SimpleBasePlayer(Looper.getMainLooper()) {
        private var nativeState = Player.STATE_BUFFERING
        override fun getState(): State = State.Builder()
            .setAvailableCommands(Player.Commands.Builder().addAll(Player.COMMAND_GET_TIMELINE,
                Player.COMMAND_GET_CURRENT_MEDIA_ITEM, Player.COMMAND_GET_METADATA).build())
            .setPlaylist(listOf(MediaItemData.Builder("item")
                .setMediaItem(MediaItem.fromUri("https://example.test/media")).setDurationUs(100_000_000).build()))
            .setPlayWhenReady(true, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
            .setPlaybackState(nativeState).build()
        fun ready() { nativeState = Player.STATE_READY; invalidateState() }
    }

    @Test fun nativePhoneSpinnerKeepsReducerDwellAcrossReadyAndHasOneVisibleIndicator() {
        val context = ContextThemeWrapper(RuntimeEnvironment.getApplication(), com.ferrex.android.R.style.Theme_Ferrex)
        val player = NativePlayer()
        val view = PhonePlayerView(context)
        val binding = PhoneBufferingIndicator()
        view.player = player
        val nativeIndicator = requireNotNull(view.findViewById<View>(Media3R.id.exo_buffering))
        var memory = PlaybackFeedbackMemory(0)
        fun render(now: Long, buffering: Boolean) {
            val step = PlaybackFeedbackReducer.reduce(memory, PlaybackFeedbackSignals(now, rendered = true,
                wanted = true, buffering = buffering, loading = buffering))
            memory = step.memory
            binding.bind(view, player, step.feedback.kind == PlaybackFeedbackKind.Buffering && step.feedback.spinner)
        }
        try {
            render(0, true)
            assertEquals(View.GONE, nativeIndicator.visibility)
            render(400, true)
            assertEquals(View.VISIBLE, nativeIndicator.visibility)
            player.ready(); ShadowLooper.idleMainLooper()
            assertEquals(Player.STATE_READY, player.playbackState)
            // This is the real native PlayerView's BUFFERING -> READY event, before another
            // reducer update. Its own updateBuffering() must not truncate the visible dwell.
            assertEquals(View.VISIBLE, nativeIndicator.visibility)
            render(550, false)
            assertEquals(View.VISIBLE, nativeIndicator.visibility)
            render(1199, false)
            assertEquals(View.VISIBLE, nativeIndicator.visibility)
            render(1200, false)
            assertEquals(View.GONE, nativeIndicator.visibility)
        } finally { binding.unbind(view); view.player = null; player.release() }
    }
}
