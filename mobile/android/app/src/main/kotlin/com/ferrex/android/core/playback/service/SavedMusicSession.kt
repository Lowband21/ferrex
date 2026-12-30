@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback.service

import android.content.Context
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import com.ferrex.android.core.playback.FerrexRenderersFactory
import com.ferrex.android.core.playback.PlayingSpectrum
import com.ferrex.android.core.browse.CatalogCommand
import com.ferrex.android.core.browse.CatalogInput
import com.ferrex.android.core.browse.SavedInput
import com.ferrex.android.core.browse.SavedMedia
import com.ferrex.android.core.playback.CatalogDataSource
import com.ferrex.android.core.playback.PlaybackControl
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow

/** The service owns both the local decoder and permission checks while
 * the UI is minimized. Ranges are independently checked on the loader. */
internal class SavedMusicSession(
    context: Context, first: SavedInput, private val queue: List<com.ferrex.connectivity.CatalogLocalStep>, firstIndex: Int,
) : DeviceMusic {
    val input = MutableStateFlow(first)
    private val scope = CoroutineScope(Dispatchers.Main.immediate + SupervisorJob())
    private var visible = false
    private var pendingVideo = first.playback.video
    private var rendered = false
    private var flush = false
    private var index = firstIndex
    override var generation = MusicOutput.nextSerial()
        private set
    override var leaving = false
        private set
    override var uncertain = false
        private set
    override val expanded = MutableStateFlow(true)
    override val art = MusicArtwork()
    override val meter = PlayingSpectrum()
    override val player = ExoPlayer.Builder(context.applicationContext, FerrexRenderersFactory(context.applicationContext, meter)).build().apply {
        setAudioAttributes(AudioAttributes.DEFAULT, true)
        setHandleAudioBecomingNoisy(true)
        setWakeMode(C.WAKE_MODE_LOCAL)
    }

    override fun current() = MusicOutput.offline.value === this && input.value.current()
    override fun owns(input: CatalogInput) = this.input.value === input
    override fun controlAllowed() = current() && !leaving && !uncertain && (!input.value.playback.video || visible)
    override fun canStep(previous: Boolean) = controlAllowed() && index >= 0 &&
        (if (previous) index > 0 else index + 1 < queue.size)

    override fun command(control: PlaybackControl): Boolean {
        if (!controlAllowed()) return false
        when (control) {
            PlaybackControl.Next, PlaybackControl.Previous -> {
                val previous = control == PlaybackControl.Previous
                if (!canStep(previous)) return false
                finish(CatalogCommand.Step(previous = previous))
            }
            is PlaybackControl.QueueJump, is PlaybackControl.Tracks -> return false
            else -> {
                if (!control.supportedBy(player)) return false
                control.applyTo(player)
            }
        }
        return true
    }

    override fun visible(active: Boolean) {
        visible = active
        if (!active && input.value.playback.video) player.pause()
        if (pendingVideo && active && controlAllowed()) { pendingVideo = false; player.play() }
    }

    private fun sample() {
        if (rendered && current() && player.playbackState == Player.STATE_READY)
            input.value.observe(player.currentPosition)
    }

    private val events = object : Player.Listener {
        override fun onPositionDiscontinuity(oldPosition: Player.PositionInfo, newPosition: Player.PositionInfo, reason: Int) {
            input.value.discontinuity()
        }
        override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
            if (playWhenReady && !controlAllowed()) player.pause()
        }
        override fun onIsPlayingChanged(isPlaying: Boolean) {
            if (isPlaying) rendered = true else { sample(); flush = true }
        }
        override fun onPlaybackStateChanged(playbackState: Int) {
            if (playbackState == Player.STATE_ENDED && rendered && current() && !leaving) {
                input.value.finished()
                finish(CatalogCommand.Step(automatic = true))
            }
        }
        override fun onPlayerError(error: PlaybackException) {
            scope.launch { yield(); MusicOutput.stop(this@SavedMusicSession) }
        }
    }

    fun start() {
        open(input.value)
        scope.launch {
            while (isActive) {
                delay(500L)
                if (!current()) { MusicOutput.stop(this@SavedMusicSession); break }
                if (!leaving && !uncertain) {
                    sample()
                    val source = input.value
                    val paused = flush
                    flush = false
                    if (!source.save(paused) && source === input.value && !leaving) {
                        uncertain = true
                        player.pause()
                        MusicOutput.changed?.invoke()
                    }
                }
            }
        }
    }

    private fun open(source: SavedInput) {
        generation = MusicOutput.nextSerial()
        input.value = source
        art.select(scope, { input.value === source && current() }) {
            withContext(Dispatchers.IO) { source.store.cover(source.key) }
        }
        rendered = false
        flush = false
        pendingVideo = source.playback.video
        val metadata = MediaMetadata.Builder().setTitle(source.item.title.title)
            .setArtist(source.item.media?.artists?.firstOrNull()).build()
        val item = MediaItem.Builder().setUri(CatalogDataSource.URI).setMediaMetadata(metadata)
            .setMediaId("saved-" + generation).build()
        player.addListener(events)
        player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
            .setTrackTypeDisabled(C.TRACK_TYPE_VIDEO, !source.playback.video).build()
        val media = CatalogDataSource.source(source, item)
        player.setMediaSource(media, source.startMs ?: 0L)
        player.prepare()
        if (!pendingVideo && controlAllowed()) player.play()
        MusicOutput.changed?.invoke()
    }

    override suspend fun saveBeforeReplacement(): Boolean {
        if (leaving || !current()) return false
        leaving = true
        player.pause()
        sample()
        uncertain = !input.value.settle()
        leaving = false
        return !uncertain && current()
    }

    override fun finish(step: CatalogCommand.Step?) {
        if (leaving) return
        if (!current()) { MusicOutput.stop(this); return }
        val move = step?.takeIf { canStep(it.previous) }
        scope.launch {
            if (!saveBeforeReplacement()) return@launch
            if (move == null) { MusicOutput.stop(this@SavedMusicSession); return@launch }
            leaving = true
            val nextIndex = if (move.previous) index - 1 else index + 1
            val next = SavedMedia.open(queue[nextIndex])
            if (next == null || !current() || next.store !== input.value.store) {
                MusicOutput.stop(this@SavedMusicSession)
                return@launch
            }
            player.removeListener(events)
            input.value.stop()
            index = nextIndex
            leaving = false
            open(next)
        }
    }

    override fun release() {
        art.clear()
        scope.cancel()
        input.value.stop()
        player.removeListener(events)
        player.release()
    }
}
