@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.ui.player

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.ProgressiveMediaSource
import androidx.media3.ui.PlayerView
import com.ferrex.android.core.browse.CatalogStream
import com.ferrex.android.core.remote.CatalogOutput
import com.ferrex.android.core.remote.RemoteRuntime
import com.ferrex.remote.core.Rendering
import com.ferrex.android.core.playback.CatalogDataSource
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/** A private stream is local to this dialog. No shared disk cache, exported
 * media session, external URI, playlist resolution or background playback. */
@Composable
internal fun CatalogPlayer(stream: CatalogStream, title: String, remote: RemoteRuntime?, back: () -> Unit, revoke: () -> Unit) {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val scope = rememberCoroutineScope()
    val player = remember(stream) {
        ExoPlayer.Builder(context).build().apply {
            setAudioAttributes(AudioAttributes.DEFAULT, true)
            setHandleAudioBecomingNoisy(true)
            if (!stream.playback.video) {
                trackSelectionParameters = trackSelectionParameters.buildUpon()
                    .setTrackTypeDisabled(C.TRACK_TYPE_VIDEO, true).build()
            }
        }
    }
    var uncertain by remember(stream) { mutableStateOf(false) }
    var leaving by remember(stream) { mutableStateOf(false) }
    var unavailable by remember(stream) { mutableStateOf(false) }
    var expired by remember(stream) { mutableStateOf(false) }
    var rendered by remember(stream) { mutableStateOf(false) }
    var pausedFlush by remember(stream) { mutableStateOf(false) }
    var foreground by remember(lifecycle) { mutableStateOf(lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) }
    val onRevoke by rememberUpdatedState(revoke)
    val onBack by rememberUpdatedState(back)

    fun sample() {
        // Initial buffering and audio-focus refusal can leave a ready
        // player at zero. Only checkpoint a session that actually played.
        if (rendered && player.playbackState == Player.STATE_READY && stream.current()) {
            stream.observe(player.currentPosition)
        }
    }
    fun invalidate() {
        if (expired) return
        expired = true
        player.stop()
        stream.stop()
        onRevoke()
    }
    fun saveAndBack() {
        if (leaving) return
        leaving = true
        player.pause()
        sample()
        scope.launch {
            try {
                if (uncertain && !stream.save(true, retry = true)) return@launch
                uncertain = !stream.save(true)
                if (!uncertain && stream.current()) onBack()
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { invalidate() }
            finally { leaving = false }
        }
    }
    BackHandler { saveAndBack() }

    // An output belongs to the original activity and remote controller. Do
    // not reconnect a released player when either is replaced in composition.
    val owner = remember(stream) { lifecycle to remote }
    LaunchedEffect(lifecycle, remote) {
        if (owner.first !== lifecycle || owner.second !== remote) invalidate()
    }
    DisposableEffect(player) {
        val output = CatalogOutput(stream.playback.video, observe = {
            if (!stream.current() || expired) null else {
                val rendering = when {
                    player.playbackState == Player.STATE_BUFFERING -> Rendering.BUFFERING
                    player.isPlaying -> Rendering.PLAYING
                    player.playbackState in setOf(Player.STATE_READY, Player.STATE_ENDED) -> Rendering.PAUSED
                    else -> Rendering.LOADING
                }
                CatalogOutput.Facts(rendering, player.currentPosition, player.duration.takeIf { it > 0 }, player.volume)
            }
        }, play = { playing ->
            if (unavailable || leaving || uncertain || !foreground) false
            else {
                if (playing && player.playbackState == Player.STATE_ENDED) player.seekTo(0)
                player.playWhenReady = playing
                true
            }
        }, seek = { ms ->
            if (!player.isCurrentMediaItemSeekable || leaving || uncertain || unavailable || !foreground) false
            else { player.seekTo(ms); true }
        }, volume = { player.volume = it }, revoke = ::invalidate)
        val available = remote?.attachCatalog(output) != false
        if (!available) unavailable = true
        val listener = object : Player.Listener {
            override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
                // A headset button or a pending controller event can arrive
                // after pause, during a retry, or after the lease expired.
                if (playWhenReady && (!foreground || leaving || uncertain || !stream.current())) player.pause()
            }
            override fun onIsPlayingChanged(isPlaying: Boolean) {
                if (isPlaying) rendered = true
                if (!isPlaying && player.playbackState == Player.STATE_READY) {
                    sample()
                    pausedFlush = true
                }
            }
            override fun onPlaybackStateChanged(playbackState: Int) {
                if (rendered && playbackState == Player.STATE_ENDED) {
                    stream.observe(0)
                    pausedFlush = true
                }
            }
            override fun onPlayerError(error: PlaybackException) {
                if (generateSequence<Throwable>(error) { it.cause }.any {
                    it is com.ferrex.android.core.browse.CatalogFailure && it.expired
                }) {
                    invalidate()
                    return
                }
                unavailable = true
                player.stop()
            }
        }
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_PAUSE) {
                foreground = false
                player.pause()
            }
            if (event == Lifecycle.Event.ON_RESUME) {
                foreground = true
                if (!stream.current()) invalidate()
            }
        }
        lifecycle.addObserver(observer)
        player.addListener(listener)
        if (available && stream.current()) {
            val source = ProgressiveMediaSource.Factory {
                CatalogDataSource(stream.network, stream.plan, stream.playback.part, stream.length, stream.type, stream::current)
            }.createMediaSource(MediaItem.fromUri(CatalogDataSource.URI))
            val resume = if (stream.replay) 0 else stream.playback.resumeMs?.toLong() ?: 0
            player.setMediaSource(source, resume)
            player.prepare()
            player.playWhenReady = lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)
        }
        onDispose {
            remote?.detachCatalog(output)
            lifecycle.removeObserver(observer)
            player.removeListener(listener)
            player.release()
            stream.stop()
        }
    }

    LaunchedEffect(player) {
        while (isActive) {
            delay(250)
            if (!stream.current()) {
                invalidate()
                break
            }
        }
    }

    // Independent of buffering, pausing and pending writes. Close buffered
    // playback whenever the server can no longer confirm this exact part.
    LaunchedEffect(player) {
        try {
            while (isActive) {
                delay(2_000)
                if (!stream.confirm()) {
                    invalidate()
                    break
                }
            }
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { invalidate() }
    }
    LaunchedEffect(player) {
        try {
            while (isActive) {
                delay(500)
                if (!stream.current()) { invalidate(); break }
                if (leaving || uncertain) continue
                sample()
                val flush = pausedFlush
                pausedFlush = false
                if (!stream.save(flush)) {
                    player.pause()
                    uncertain = true
                }
            }
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { invalidate() }
    }
    Column(Modifier.fillMaxSize().safeDrawingPadding().padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(title, style = MaterialTheme.typography.titleLarge, maxLines = 2)
        if (unavailable) {
            Text("Cannot start playback. Finish any active session or watch party, then check the media format and server connection.")
            Spacer(Modifier.weight(1f))
        } else {
            key(player) { AndroidView(factory = { PlayerView(it).apply {
                this.player = player
                if (!stream.playback.video) controllerShowTimeoutMs = 0
            } }, modifier = Modifier.weight(1f).fillMaxWidth(),
                update = { it.useController = foreground && !leaving && !uncertain && !expired },
                onRelease = { it.player = null }) }
        }
        if (uncertain) FerrexFeedback("Save not confirmed", "Retry sends the same position before saving newer progress.",
            FeedbackKind.WarningToast, toastAlignment = Alignment.TopCenter)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(enabled = !leaving, onClick = ::saveAndBack) {
                Text(if (leaving) "Saving…" else if (uncertain) "Retry save" else "Save and back")
            }
            if (uncertain) TextButton(enabled = !leaving, onClick = back) { Text("Leave without saving") }
        }
    }
}
