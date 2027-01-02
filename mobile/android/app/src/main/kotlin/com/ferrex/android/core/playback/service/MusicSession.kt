@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback.service

import android.content.Context
import android.content.Intent
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import com.ferrex.android.core.playback.FerrexRenderersFactory
import com.ferrex.android.core.playback.PlayingSpectrum
import androidx.media3.exoplayer.source.MediaSource
import com.ferrex.android.core.browse.CatalogBrowser
import com.ferrex.android.core.browse.CatalogCommand
import com.ferrex.android.core.browse.CatalogStream
import com.ferrex.android.core.browse.CatalogInput
import com.ferrex.android.core.browse.PreparedRecording
import com.ferrex.android.core.playback.CatalogDataSource
import com.ferrex.android.core.playback.PlaybackControl
import com.ferrex.android.core.remote.CatalogOutput
import com.ferrex.android.core.remote.RemoteRuntime
import com.ferrex.connectivity.CatalogRepeat
import com.ferrex.remote.core.Rendering
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first

/** A single process output for admitted music. An Activity can attach UI,
 * but only this owner advances the queue, renews leases and writes progress. */
internal interface DeviceMusic {
    val player: ExoPlayer
    val art: MusicArtwork
    val meter: PlayingSpectrum
    val generation: Long
    val leaving: Boolean
    val uncertain: Boolean
    val expanded: MutableStateFlow<Boolean>
    fun current(): Boolean
    fun controlAllowed(): Boolean
    fun owns(input: CatalogInput): Boolean
    fun canStep(previous: Boolean): Boolean
    fun command(control: PlaybackControl): Boolean
    fun visible(active: Boolean)
    fun finish(step: CatalogCommand.Step? = null)
    suspend fun saveBeforeReplacement(): Boolean
    fun release()
}

internal object MusicOutput {
    private val saved = MutableStateFlow<SavedMusicSession?>(null)
    val offline = saved.asStateFlow()
    fun selected(): DeviceMusic? = active.value ?: saved.value

    fun playSaved(context: Context, next: SavedMusicSession): Boolean {
        if (selected() != null || PlaybackServiceConnection.current()?.activeRoute != null) return false
        val app = context.applicationContext
        if (PlaybackServiceConnection.current() != null) {
            runCatching { app.startService(Intent(app, FerrexPlaybackService::class.java)) }
        }
        saved.value = next
        next.start()
        changed?.invoke()
        return true
    }

    private val active = MutableStateFlow<MusicSession?>(null)
    val session = active.asStateFlow()
    var changed: (() -> Unit)? = null
    private var serial = 0L
    internal fun nextSerial() = ++serial

    fun start(context: Context, source: CatalogBrowser, stream: CatalogStream, remote: RemoteRuntime?): Boolean {
        val app = context.applicationContext
        val host = PlaybackServiceConnection.current() ?: return false
        if (host.activeRoute != null || !stream.current() || (stream.playback.video && stream.partyVisit == null)) return false
        if (selected() != null) return false
        if (runCatching { app.startService(Intent(app, FerrexPlaybackService::class.java)) }.getOrNull() == null) return false
        val browser = source.detachMusic(stream) ?: return false
        val next = MusicSession(app, browser, remote)
        active.value = next
        if (!next.open(stream)) { stop(next); return false }
        return true
    }

    suspend fun yieldForNewItem(): Boolean {
        val old = selected() ?: return true
        if (old is MusicSession && old.leaving && old.group) {
            return withTimeoutOrNull(8_000) { active.first { it !== old }; selected() == null } == true
        }
        if (!old.saveBeforeReplacement() || selected() !== old) return false
        stop(old)
        return true
    }

    fun stop(expected: DeviceMusic? = null) {
        val old = selected() ?: return
        if (expected != null && old !== expected) return
        saved.value = null
        active.value = null
        changed?.invoke()
        old.release()
    }
}

internal class MusicSession(
    context: Context, val browser: CatalogBrowser, val remote: RemoteRuntime?,
) : DeviceMusic {
    val group get() = stream?.partyVisit != null
    override fun owns(input: CatalogInput) = browser.state.value.playback === input
    private val sharing = MutableStateFlow<CarLibrary?>(null)
    val car = sharing.asStateFlow()

    fun listenOnDevices(): Boolean {
        val old = stream ?: return false
        if (!controlAllowed() || !rendered || group) return false
        val station = old.deviceStation() ?: return false
        val playing = player.playWhenReady
        return remote?.party?.playQueue(station, { player.currentPosition }, playing) {
            controlAllowed() && stream === old && old.deviceStation() == station && player.playWhenReady == playing
        } == true
    }

    fun allowCar(allowed: Boolean) {
        if (allowed && (group || sharing.value != null || !controlAllowed() || stream?.playback?.video != false)) return
        sharing.value?.close()
        sharing.value = if (allowed) CarLibrary(this) else null
        MusicOutput.changed?.invoke()
    }

    fun carLibrary(): CarLibrary? = sharing.value?.takeIf {
        controlAllowed() && stream?.playback?.video == false
    }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var verification: Job? = null
    private var recording: Job? = null
    private var preparing: Job? = null
    private var alarm: Job? = null
    private var ahead: PreparedRecording? = null
    private var attempted = false
    private var retired: CatalogStream? = null
    private var settling: Job? = null
    private var output: CatalogOutput? = null
    private var stream: CatalogStream? = null
    // Remote volume remains independent of per-recording ReplayGain.
    private var outputVolume = 1f
    private var rendered = false
    private var flush = false
    private var videoVisible = false
    private var pendingPicture = false
    override var generation = MusicOutput.nextSerial()
        private set
    override var leaving = false
        private set
    override var uncertain = false
        private set
    override val expanded = MutableStateFlow(true)
    override val art = MusicArtwork()
    override val meter = PlayingSpectrum()
    private val sound = FerrexRenderersFactory(context, meter)
    override val player = ExoPlayer.Builder(context, sound).build().apply {
        setAudioAttributes(AudioAttributes.DEFAULT, true)
        setHandleAudioBecomingNoisy(true)
        setWakeMode(C.WAKE_MODE_NETWORK)
    }

    override fun current(): Boolean = MusicOutput.session.value === this && stream?.current() == true
    override fun controlAllowed() = current() && !leaving && !uncertain && (stream?.playback?.video != true || videoVisible)

    override fun visible(active: Boolean) {
        videoVisible = active
        if (!active && stream?.playback?.video == true) player.pause()
        if (active && pendingPicture && controlAllowed()) {
            pendingPicture = false
            if (!group) player.play()
        }
    }

    override fun canStep(previous: Boolean): Boolean {
        if (group) return controlAllowed() && remote?.party?.canStepPlaylist(previous) == true
        val order = browser.state.value.order ?: return false
        return controlAllowed() && (order.repeat == CatalogRepeat.ALL ||
            if (previous) order.index > 0u else order.index + 1u < order.total)
    }

    override fun command(control: PlaybackControl): Boolean {
        if (!controlAllowed()) return false
        if (group && control !is PlaybackControl.Volume && control !is PlaybackControl.Muted)
            return remote?.party?.intercept(control) == true
        return renderer(control)
    }

    private fun renderer(control: PlaybackControl): Boolean {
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

    private fun sample() {
        if (rendered && current() && player.playbackState == Player.STATE_READY)
            stream?.observe(player.currentPosition)
    }

    private fun mediaSource(source: CatalogStream, title: String, artist: String, id: String): MediaSource {
        val metadata = MediaMetadata.Builder().setTitle(title).setArtist(artist).setSubtitle(artist).build()
        val item = MediaItem.Builder().setUri(CatalogDataSource.URI).setMediaMetadata(metadata)
            .setMediaId(id).build()
        return CatalogDataSource.source(source, item)
    }

    private fun cancelAhead() {
        preparing?.cancel()
        preparing = null
        val prepared = ahead ?: return
        ahead = null
        if (player.mediaItemCount > 1 && player.currentMediaItemIndex == 0) player.removeMediaItem(1)
        prepared.stream.stop()
    }

    // Speculate on at most one compatible recording near the end of a
    // playing track. Failure to prepare it leaves normal advancement available.
    private fun prepareAhead(source: CatalogStream) {
        if (attempted || retired != null || !player.isPlaying || !rendered || source.playback.video ||
            player.duration <= 0 || player.duration - player.currentPosition !in 1_500L..12_000L) return
        attempted = true
        preparing = scope.launch {
            try {
                val loaded = browser.prepareRecording() ?: return@launch
                if (stream !== source || !controlAllowed() || player.mediaItemCount != 1 ||
                    player.playbackState == Player.STATE_ENDED) {
                    loaded.stream.stop()
                    return@launch
                }
                ahead = loaded
                val artist = loaded.detail.media?.artists?.joinToString(" · ").orEmpty()
                player.addMediaSource(mediaSource(loaded.stream, loaded.detail.summary.title, artist,
                    "ferrex-next-" + loaded.slot.number))
                while (isActive && ahead === loaded) {
                    delay(2_000)
                    if (ahead === loaded && !loaded.stream.confirm()) {
                        if (ahead === loaded) cancelAhead()
                        break
                    }
                }
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { if (stream === source) cancelAhead() }
        }
    }

    private suspend fun settlePrevious(retry: Boolean): Boolean {
        val previous = retired ?: return true
        if (retry && !previous.save(true, retry = true)) return false
        if (!previous.save(true)) return false
        previous.stop()
        retired = null
        return true
    }

    private fun commit(next: PreparedRecording, complete: Boolean) {
        val old = stream ?: return
        if (retired != null || !current() || leaving || !browser.commitRecording(next)) {
            player.pause()
            scope.launch { yield(); MusicOutput.stop(this@MusicSession) }
            return
        }
        if (complete && rendered) old.finished()
        ahead = null
        preparing?.cancel()
        verification?.cancel()
        recording?.cancel()
        output?.let { remote?.detachCatalog(it) }
        output = null
        player.removeListener(events)
        retired = old
        if (!open(next.stream, continuing = true)) {
            player.pause()
            scope.launch { yield(); MusicOutput.stop(this@MusicSession) }
            return
        }
        settling = scope.launch {
            try {
                if (!settlePrevious(false)) {
                    uncertain = true
                    player.pause()
                    MusicOutput.changed?.invoke()
                }
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { MusicOutput.stop(this@MusicSession) }
        }
    }

    private val events = object : Player.Listener {
        override fun onPositionDiscontinuity(
            oldPosition: Player.PositionInfo,
            newPosition: Player.PositionInfo,
            reason: Int,
        ) {
            if (reason != Player.DISCONTINUITY_REASON_AUTO_TRANSITION) stream?.discontinuity()
        }
        override fun onMediaItemTransition(mediaItem: MediaItem?, reason: Int) {
            val next = ahead ?: return
            if (mediaItem?.mediaId != "ferrex-next-" + next.slot.number) return
            commit(next, reason == Player.MEDIA_ITEM_TRANSITION_REASON_AUTO)
        }
        override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
            if (playWhenReady && !controlAllowed()) player.pause()
        }
        override fun onIsPlayingChanged(isPlaying: Boolean) {
            if (isPlaying) rendered = true else { sample(); flush = true }
        }
        override fun onPlaybackStateChanged(playbackState: Int) {
            if (playbackState == Player.STATE_ENDED && rendered && current() && !leaving) {
                stream?.finished()
                if (group) {
                    output?.let { remote?.party?.endCatalog(it) }
                    finish()
                } else finish(CatalogCommand.Step(automatic = true))
            }
        }
        override fun onPlayerError(error: PlaybackException) {
            scope.launch { yield(); MusicOutput.stop(this@MusicSession) }
        }
    }

    fun open(next: CatalogStream, continuing: Boolean = false): Boolean {
        if (!next.current() || MusicOutput.session.value !== this) return false
        val screen = browser.state.value
        val detail = screen.detail ?: return false
        val title = detail.summary.title
        if (screen.selected?.family != "music" || screen.playback !== next) return false
        val artist = detail.media?.artists?.joinToString(" · ").orEmpty()
        generation = MusicOutput.nextSerial()
        stream = next
        sound.pace.ppm = 0
        art.select(scope, { stream === next && current() }) {
            browser.cover(screen.visit, detail.summary)
        }
        val trim = screen.trim
        player.volume = outputVolume * trim
        attempted = false
        rendered = continuing && player.isPlaying
        flush = false
        uncertain = false
        leaving = false
        videoVisible = false
        pendingPicture = next.playback.video
        if (pendingPicture) expanded.value = true
        var acquiring = false
        val route = CatalogOutput(next.playback.video, observe = {
            if (!current() || stream !== next) null else {
                val rendering = when {
                    player.isPlaying -> Rendering.PLAYING
                    player.playbackState == Player.STATE_BUFFERING -> Rendering.BUFFERING
                    else -> Rendering.PAUSED
                }
                CatalogOutput.Facts(rendering, player.currentPosition, player.duration.takeIf { it > 0 }, outputVolume)
            }
        }, play = { stream === next && renderer(PlaybackControl.SetPlaying(it)) },
            seek = { stream === next && renderer(PlaybackControl.Seek(it)) },
            volume = { if (stream === next && controlAllowed()) {
                outputVolume = it.coerceIn(0f, 1f)
                player.volume = if (acquiring) 0f else outputVolume * trim
            } },
            revoke = { if (stream === next) MusicOutput.stop(this) },
            target = next.videoTarget(), ticket = next.partyVisit,
            speed = { if (stream === next) player.setPlaybackSpeed(it.coerceIn(0.5f, 2f)) },
            muted = { if (stream === next) {
                acquiring = it
                player.volume = if (it) 0f else outputVolume * trim
            } },
            pace = { if (stream === next) sound.pace.ppm = it },
            finishVideo = { if (stream === next) finish() })
        if (remote?.attachCatalog(route) == false) return false
        output = route
        player.addListener(events)
        if (continuing) {
            // Keep the audio sink and decoder timeline. Remove only the
            // occurrence that Media3 has already finished rendering.
            if (player.currentMediaItemIndex == 1) player.removeMediaItem(0)
        } else {
            player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
                .setTrackTypeDisabled(C.TRACK_TYPE_VIDEO, !next.playback.video).build()
            val source = mediaSource(next, title, artist, "ferrex-listening-$generation")
            player.setMediaSource(source, next.startMs ?: if (next.replay) 0L else next.playback.resumeMs?.toLong() ?: 0L)
            player.prepare()
        }
        MusicOutput.changed?.invoke()
        if (!next.playback.video && !continuing && !group) player.play()
        verification = guard(next, 2_000L) {
            if (!next.confirm()) MusicOutput.stop(this)
            val previous = retired
            if (previous != null && !previous.confirm() && retired === previous) MusicOutput.stop(this)
        }
        recording = guard(next, 500L) {
            if (!uncertain && !leaving) {
                if (!group) prepareAhead(next)
                sample()
                val now = flush
                flush = false
                if (!next.save(now)) {
                    uncertain = true
                    player.pause()
                    MusicOutput.changed?.invoke()
                }
            }
        }
        return true
    }

    private fun guard(source: CatalogStream, every: Long, work: suspend () -> Unit): Job = scope.launch {
        try {
            while (isActive && stream === source) {
                delay(every)
                if (stream !== source) return@launch
                if (!current()) { MusicOutput.stop(this@MusicSession); return@launch }
                work()
            }
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { if (stream === source) MusicOutput.stop(this@MusicSession) }
    }

    fun insert(visit: com.ferrex.presentation.core.CatalogVisit,
               rows: List<com.ferrex.connectivity.CatalogTitle>, next: Boolean): Boolean {
        if (group || !controlAllowed() || browser.state.value.visit != visit) return false
        cancelAhead()
        attempted = false
        val added = browser.insert(visit, rows, next)
        if (added) MusicOutput.changed?.invoke()
        return added
    }

    fun send(command: CatalogCommand) {
        if (!current() || leaving) return
        if (command is CatalogCommand.Step) { finish(command); return }
        val visit = browser.state.value.visit
        if (command !is CatalogCommand.QueuePage) {
            cancelAhead()
            attempted = false
        }
        scope.launch {
            browser.act(visit, command)
            if (command is CatalogCommand.Sleep && browser.state.value.visit == visit) {
                alarm?.cancel()
                val minutes = browser.state.value.order?.sleepMinutes
                if (minutes != null && minutes > 0u) alarm = scope.launch {
                    // Independent of network saves, activity lifetime and song changes.
                    delay(minutes.toLong() * 60_000L)
                    while (isActive) {
                        // A sequential transition temporarily has no active screen.
                        if (leaving) { delay(100); continue }
                        if (browser.state.value.order?.sleepMinutes != minutes) break
                        if (current() && browser.takeSleepPause()) {
                            cancelAhead()
                            attempted = false
                            player.pause()
                            flush = true
                            MusicOutput.changed?.invoke()
                            break
                        }
                        delay(250)
                    }
                }
            }
            MusicOutput.changed?.invoke()
        }
    }

    override suspend fun saveBeforeReplacement(): Boolean {
        val old = stream ?: return false
        if (leaving || uncertain || !current()) return false
        leaving = true
        sample()
        player.pause()
        return try {
            settling?.join()
            if (!settlePrevious(false)) return false
            old.save(true).also { if (!it) uncertain = true }
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { false }
        finally { leaving = false }
    }

    override fun finish(step: CatalogCommand.Step?) {
        if (group && step != null) {
            remote?.party?.channelStep(step.previous)
            return
        }
        val old = stream ?: return
        if (!current() || leaving) return
        leaving = true
        sample()
        player.pause()
        val shown = browser.state.value.visit
        cancelAhead()
        scope.launch {
            try {
                settling?.join()
                if (retired != null) {
                    if (!settlePrevious(true)) return@launch
                    uncertain = false
                }
                if (uncertain && !old.save(true, retry = true)) return@launch
                uncertain = !old.save(true)
                if (uncertain || !current()) return@launch
                if (step == null) { MusicOutput.stop(this@MusicSession); return@launch }
                verification?.cancel()
                recording?.cancel()
                output?.let { remote?.detachCatalog(it) }
                output = null
                player.removeListener(events)
                browser.act(shown, step)
                val upcoming = browser.state.value.playback
                if (upcoming == null || !open(upcoming)) MusicOutput.stop(this@MusicSession)
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { MusicOutput.stop(this@MusicSession) }
            finally {
                leaving = false
                MusicOutput.changed?.invoke()
            }
        }
    }

    override fun release() {
        sharing.value?.close()
        sharing.value = null
        art.clear()
        scope.cancel()
        ahead?.stream?.stop()
        retired?.stop()
        output?.let { remote?.detachCatalog(it) }
        output = null
        stream?.stop()
        stream = null
        browser.close()
        player.removeListener(events)
        player.release()
    }
}
