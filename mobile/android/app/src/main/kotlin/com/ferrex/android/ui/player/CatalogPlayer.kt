@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.ui.player

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.clickable
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle
import com.ferrex.connectivity.CatalogCues
import com.ferrex.connectivity.CatalogNotes
import com.ferrex.connectivity.CatalogWindow
import com.ferrex.android.core.browse.CatalogCommand
import com.ferrex.connectivity.MarkerKind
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
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.Tracks
import androidx.media3.common.TrackSelectionOverride
import com.ferrex.presentation.core.DialogueTrack
import com.ferrex.presentation.ffi.selectDialogue
import androidx.media3.exoplayer.ExoPlayer
import com.ferrex.android.core.playback.FerrexRenderersFactory
import androidx.media3.ui.PlayerView
import com.ferrex.android.core.browse.CatalogInput
import com.ferrex.android.core.remote.CatalogOutput
import com.ferrex.android.core.remote.RemoteRuntime
import com.ferrex.remote.core.Rendering
import com.ferrex.android.core.playback.CatalogDataSource
import com.ferrex.android.core.playback.CatalogHls
import com.ferrex.android.core.playback.RenderedVideo
import com.ferrex.android.core.browse.CatalogStream
import androidx.media3.common.MediaItem
import com.ferrex.android.core.playback.service.DeviceMusic
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/** Private video remains local to this dialog. A verified music output
 * instead lends its service player to the screen without giving up ownership. */
@Composable
internal fun CatalogPlayer(stream: CatalogInput, title: String, remote: RemoteRuntime?, notes: CatalogNotes? = null,
    order: CatalogWindow? = null, send: (CatalogCommand) -> Unit = {}, music: DeviceMusic? = null,
    trim: Float = 1f,
    renderers: (android.content.Context) -> androidx.media3.exoplayer.RenderersFactory = { FerrexRenderersFactory(it) },
    back: () -> Unit, revoke: () -> Unit) {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val scope = rememberCoroutineScope()
    val player = remember(stream, music) {
        music?.player ?: ExoPlayer.Builder(context, renderers(context)).build().apply {
            setAudioAttributes(AudioAttributes.DEFAULT, true)
            setHandleAudioBecomingNoisy(true)
            if (!stream.playback.video) {
                trackSelectionParameters = trackSelectionParameters.buildUpon()
                    .setTrackTypeDisabled(C.TRACK_TYPE_VIDEO, true).build()
            }
        }
    }
    var clock by remember(stream) { mutableLongStateOf(0L) }
    var hasOutput by remember(stream) { mutableStateOf(music != null) }
    var selectingVideo by remember(stream) { mutableStateOf(false) }
    var conversion by remember(stream) { mutableStateOf<RenderedVideo?>(null) }
    var dialogueApplied by remember(stream) { mutableStateOf(false) }
    var languageNotice by remember(stream) { mutableStateOf<String?>(null) }
    var adjustment by remember(stream) { mutableIntStateOf(notes?.viewer?.lyricOffsetMs ?: 0) }
    var showSpectrum by remember(music) { mutableStateOf(false) }
    var isPlaying by remember(stream) { mutableStateOf(false) }
    var showLyrics by remember(stream) { mutableStateOf(!stream.playback.video) }
    var follows by remember(stream) { mutableStateOf(true) }
    val cues = remember(notes) { notes?.let { CatalogCues(it) } }
    val cue = remember(cues, clock, adjustment) { cues?.current(clock.toULong(), adjustment) }
    val lyrics = notes?.lyrics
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
    val partyTarget = remember(stream) { (stream as? CatalogStream)?.videoTarget() }
    val watchParty = remote?.party?.takeIf { partyTarget != null }
    val room = watchParty?.state?.collectAsState()?.value
    val following = room?.current != null && !room.browsing
    val currentOrder by rememberUpdatedState(order)
    val outputCommand by rememberUpdatedState(send)
    var queueOpen by remember(stream) { mutableStateOf(false) }
    fun finish(transition: CatalogCommand.Step? = null) {
        if (music != null) { music.finish(transition); return }
        if (leaving) return
        leaving = true
        player.pause()
        sample()
        scope.launch {
            try {
                if (uncertain && !stream.save(true, retry = true)) return@launch
                uncertain = !stream.save(true)
                if (!uncertain && stream.current()) {
                    if (transition == null) onBack() else outputCommand(transition)
                }
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { invalidate() }
            finally { leaving = false }
        }
    }
    BackHandler {
        if (music != null && !stream.playback.video) music.expanded.value = false
        else finish()
    }

    if (music == null) {
    // An output belongs to the original activity and remote controller. Do
    // not reconnect a released player when either is replaced in composition.
    val owner = remember(stream) { lifecycle to remote }
    LaunchedEffect(lifecycle, remote) {
        if (owner.first !== lifecycle || owner.second !== remote) invalidate()
    }
    DisposableEffect(player) {
        var outputVolume = 1f
        var acquiring = false
        player.volume = trim
        val output = CatalogOutput(stream.playback.video, observe = {
            if (!stream.current() || expired) null else {
                val rendering = when {
                    player.playbackState == Player.STATE_BUFFERING -> Rendering.BUFFERING
                    player.isPlaying -> Rendering.PLAYING
                    player.playbackState in setOf(Player.STATE_READY, Player.STATE_ENDED) -> Rendering.PAUSED
                    else -> Rendering.LOADING
                }
                CatalogOutput.Facts(rendering, player.currentPosition, player.duration.takeIf { it > 0 },
                    outputVolume, player.playbackParameters.speed, player.bufferedPosition)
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
        }, volume = { outputVolume = it.coerceIn(0f, 1f); player.volume = if (acquiring) 0f else outputVolume * trim },
            revoke = ::invalidate, target = partyTarget, ticket = (stream as? CatalogStream)?.partyVisit,
            speed = { player.setPlaybackSpeed(it.coerceIn(0.5f, 2f)) },
            muted = { acquiring = it; player.volume = if (acquiring) 0f else outputVolume * trim },
            finishVideo = { finish() })
        val available = remote?.attachCatalog(output) != false
        hasOutput = available
        if (!available) unavailable = true
        val listener = object : Player.Listener {
            override fun onPositionDiscontinuity(
                oldPosition: Player.PositionInfo,
                newPosition: Player.PositionInfo,
                reason: Int,
            ) {
                if (reason != Player.DISCONTINUITY_REASON_AUTO_TRANSITION) stream.discontinuity()
            }

            override fun onTracksChanged(tracks: Tracks) {
                if (dialogueApplied || conversion != null || !stream.playback.video || !stream.current()) return
                val code = notes?.viewer?.let { it.dialogue ?: it.inheritedDialogue } ?: return
                if (tracks.groups.none { it.type == C.TRACK_TYPE_AUDIO }) return
                dialogueApplied = true
                languageNotice = player.applyDialogue(code, tracks)
            }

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
                    stream.finished()
                    pausedFlush = true
                    if (watchParty?.watching == true) {
                        watchParty.endCatalog(output)
                        finish()
                    } else if (currentOrder != null) finish(CatalogCommand.Step(automatic = true))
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
            val source = CatalogDataSource.source(stream)
            val resume = stream.startMs ?: if (stream.replay) 0 else stream.playback.resumeMs?.toLong() ?: 0
            player.setMediaSource(source, resume)
            player.prepare()
            player.playWhenReady = watchParty?.watching != true && lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)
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
            delay(if (lyrics != null) 90 else 250)
            if (player.playbackState == Player.STATE_READY && !player.isLoading || player.isPlaying) {
                clock = player.currentPosition.coerceAtLeast(0)
            }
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
    } else {
        DisposableEffect(lifecycle, music, stream) {
            val observer = LifecycleEventObserver { _, event ->
                when (event) {
                    Lifecycle.Event.ON_PAUSE -> { foreground = false; music.visible(false) }
                    Lifecycle.Event.ON_RESUME -> { foreground = true; music.visible(true) }
                    else -> Unit
                }
            }
            lifecycle.addObserver(observer)
            music.visible(foreground)
            onDispose {
                lifecycle.removeObserver(observer)
                if (music.owns(stream)) music.visible(false)
            }
        }
        LaunchedEffect(music, stream) {
            while (isActive && music.current() && music.owns(stream)) {
                clock = player.currentPosition.coerceAtLeast(0)
                isPlaying = player.isPlaying
                uncertain = music.uncertain
                leaving = music.leaving
                delay(if (lyrics != null) 90 else 250)
            }
        }
    }
    Column(Modifier.fillMaxSize().safeDrawingPadding().padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp)) {
        val spectrumVisible = showSpectrum && music != null && !stream.playback.video
        if (music != null && !stream.playback.video) {
            Row {
                TextButton(onClick = { music.expanded.value = false }) { Text("Keep listening") }
                TextButton(onClick = { showSpectrum = !showSpectrum }) {
                    Text(if (showSpectrum) "Hide spectrum" else "Spectrum")
                }
            }
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(title, style = MaterialTheme.typography.titleLarge, maxLines = 2, modifier = Modifier.weight(1f))
            if (hasOutput && watchParty != null && room?.available == true) {
                TextButton(enabled = !leaving && foreground && !expired, onClick = { watchParty.open() }) {
                    Text(if (following) "Party controls" else "Watch party")
                }
            }
            if (hasOutput && stream is CatalogStream && stream.playback.video && notes != null) {
                TextButton(enabled = !leaving && foreground && !uncertain && !expired,
                    onClick = { selectingVideo = true }) { Text(conversion?.label ?: "Picture and sound") }
                if (selectingVideo) CatalogVideoOptions(stream, conversion,
                    notes.viewer?.let { it.dialogue ?: it.inheritedDialogue }, { selectingVideo = false }) { choice ->
                    selectingVideo = false
                    if (foreground && !leaving && !uncertain && !expired && stream.current() &&
                        (music == null || (music.owns(stream) && music.controlAllowed()))) {
                        val at = if (unavailable && !rendered) stream.startMs ?:
                            (if (stream.replay) 0L else stream.playback.resumeMs?.toLong() ?: 0L)
                            else player.currentPosition.coerceAtLeast(0L)
                        val resume = player.playWhenReady || unavailable
                        val item = (player.currentMediaItem?.buildUpon() ?: MediaItem.Builder())
                            .setUri(CatalogDataSource.URI).build()
                        val chosen = if (choice != null) CatalogHls.source(stream, choice, item)
                            else CatalogDataSource.source(stream, item)
                        player.pause()
                        stream.discontinuity()
                        conversion = choice
                        languageNotice = null
                        player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
                            .clearOverridesOfType(C.TRACK_TYPE_AUDIO).clearOverridesOfType(C.TRACK_TYPE_TEXT)
                            .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, choice != null).build()
                        dialogueApplied = false
                        unavailable = false
                        player.setMediaSource(chosen, at)
                        player.prepare()
                        player.playWhenReady = resume
                    }
                }
            }
        }
        if (unavailable) {
            Text("Cannot start playback. Finish any active session or watch party, then check the media format and server connection.")
            Spacer(Modifier.weight(1f))
        } else {
            val usable = foreground && !leaving && !uncertain && !expired
            languageNotice?.let { Text(it, style = MaterialTheme.typography.labelMedium) }
            val quality = stream.playback.audioKbps?.let { "AAC · stereo · " + it + " kbps" } ?: notes?.quality
            if (!quality.isNullOrBlank()) Text(quality, style = MaterialTheme.typography.labelMedium)
            if (!stream.playback.video && com.ferrex.android.BuildConfig.FLAVOR != "tv" &&
                music is com.ferrex.android.core.playback.service.MusicSession) {
                val car by music.car.collectAsState()
                TextButton(enabled = usable, onClick = { music.allowCar(car == null) }) {
                    Text(if (car == null) "Share this library with Android Auto for this session" else "End Android Auto sharing")
                }
            }
            notes?.cueTracks?.takeIf { it.isNotEmpty() }?.let { tracks ->
                var expanded by remember(stream) { mutableStateOf(false) }
                Box {
                    TextButton(enabled = usable, onClick = { expanded = true }) {
                        Text(cue?.track?.let { tracks.getOrNull(it.toInt())?.title } ?: "Disc tracks")
                    }
                    DropdownMenu(expanded, onDismissRequest = { expanded = false }) {
                        tracks.forEach { track ->
                            DropdownMenuItem(text = { Text(track.number.toString() + " · " + track.title) },
                                enabled = usable && player.isCurrentMediaItemSeekable,
                                onClick = { expanded = false; player.seekTo(track.startMs.toLong()) })
                        }
                    }
                }
            }
            if (order == null && music != null && (music.canStep(true) || music.canStep(false))) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
                    TextButton(enabled = usable && music.canStep(true),
                        onClick = { finish(CatalogCommand.Step(previous = true)) }) { Text("Previous") }
                    TextButton(enabled = usable && music.canStep(false),
                        onClick = { finish(CatalogCommand.Step()) }) { Text("Next") }
                }
            }
            if (following && watchParty != null) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
                    TextButton(enabled = usable, onClick = {
                        watchParty.intercept(com.ferrex.android.core.playback.PlaybackControl.SeekBack)
                    }) { Text("Back") }
                    TextButton(enabled = usable, onClick = watchParty::toggle) {
                        Text(if (room?.current?.timeline?.ratePpm == 0) "Play together" else "Pause together")
                    }
                    TextButton(enabled = usable, onClick = {
                        watchParty.intercept(com.ferrex.android.core.playback.PlaybackControl.SeekForward)
                    }) { Text("Forward") }
                }
            } else if (order != null) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
                    TextButton(enabled = usable && order.index > 0u,
                        onClick = { finish(CatalogCommand.Step(previous = true)) }) { Text("Previous") }
                    TextButton(onClick = { queueOpen = !queueOpen }) {
                        Text("Queue " + (order.index + 1u) + " / " + order.total)
                    }
                    TextButton(enabled = usable && (order.index + 1u < order.total || order.repeat.name == "ALL"),
                        onClick = { finish(CatalogCommand.Step()) }) { Text("Next") }
                }
                if (queueOpen) {
                    AlertDialog(onDismissRequest = { queueOpen = false }, title = { Text("Queue") },
                        text = {
                            LazyColumn {
                                items(order.rows.size) { index ->
                                    val slot = order.rows[index]
                                    val active = slot.number == order.current
                                    Row(verticalAlignment = Alignment.CenterVertically) {
                                        TextButton(modifier = Modifier.weight(1f), enabled = !active && usable && slot.title.available,
                                            onClick = { queueOpen = false; finish(CatalogCommand.Step(slot = slot.number)) }) {
                                            Text(if (active) "Playing · " + slot.title.title else slot.title.title)
                                        }
                                        if (!active) {
                                            if (index > 0) TextButton(onClick = {
                                                send(CatalogCommand.Earlier(slot.number, order.rows[index - 1].number))
                                            }) { Text("Up") }
                                            TextButton(onClick = { send(CatalogCommand.Remove(slot.number)) }) { Text("Remove") }
                                        }
                                    }
                                }
                            }
                        },
                        dismissButton = {
                            TextButton(onClick = { send(CatalogCommand.Shuffle) }) {
                                Text(if (order.shuffled) "Restore" else "Shuffle")
                            }
                            TextButton(onClick = { send(CatalogCommand.Repeat) }) {
                                Text("Repeat " + order.repeat.name.lowercase())
                            }
                        },
                        confirmButton = { TextButton(onClick = { queueOpen = false }) { Text("Done") } })
                }
            }
            notes?.related?.firstOrNull()?.takeUnless { following }?.let { link ->
                val label = when {
                    notes.episode != null && link.sameTimeline -> "Switch to " + link.title
                    notes.episode != null -> "Start " + link.title
                    link.sameTimeline && link.video -> "Watch here"
                    link.sameTimeline -> "Listen here"
                    link.video -> "Start video cut"
                    else -> "Start recording"
                }
                TextButton(enabled = usable, onClick = {
                    finish(CatalogCommand.Step(alternate = link.item, clock = player.currentPosition))
                }) { Text(label) }
            }
            if (lyrics != null) {
                TextButton(onClick = {
                    showLyrics = spectrumVisible || !showLyrics
                    showSpectrum = false
                }) { Text(if (showLyrics && !spectrumVisible) "Hide lyrics" else "Lyrics") }
            }
            if (spectrumVisible && music != null) {
                SpectrumView(music.meter, usable && isPlaying, Modifier.fillMaxWidth().weight(1f))
            } else if (showLyrics && lyrics != null && cues != null) {
                val active = cue?.line?.toInt()
                val rows = rememberLazyListState()
                val timed = lyrics.lines.firstOrNull()?.atMs != null
                LaunchedEffect(active, follows) {
                    if (active != null && follows) rows.scrollToItem((active - 2).coerceAtLeast(0))
                }
                LazyColumn(modifier = Modifier.weight(1f).fillMaxWidth(), state = rows,
                    verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    items(lyrics.lines.size) { index ->
                        val line = lyrics.lines[index]
                        val words = if (cue != null && active == index && cue.word.isNotEmpty()) {
                            buildAnnotatedString {
                                append(cue.prior)
                                withStyle(SpanStyle(color = MaterialTheme.colorScheme.primary)) { append(cue.word) }
                                append(cue.rest)
                            }
                        } else androidx.compose.ui.text.AnnotatedString(line.text)
                        Text(words,
                            style = if (active == index) MaterialTheme.typography.titleLarge else MaterialTheme.typography.titleMedium,
                            color = if (active == index || !timed) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.fillMaxWidth().clickable(enabled = timed && usable && player.isCurrentMediaItemSeekable) {
                                cues.seekTo(index.toUInt(), adjustment)?.let { player.seekTo(it.toLong()) }
                            }.padding(vertical = 6.dp))
                    }
                }
                if (timed) Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    TextButton(onClick = { adjustment = (adjustment - 100).coerceAtLeast(-30_000) }) { Text("−") }
                    TextButton(onClick = { adjustment = 0 }) { Text("$adjustment ms") }
                    TextButton(onClick = { adjustment = (adjustment + 100).coerceAtMost(30_000) }) { Text("+") }
                    Spacer(Modifier.weight(1f))
                    FilterChip(selected = follows, onClick = { follows = !follows }, label = { Text("Follow") })
                }
            }
            cue?.skip?.let { marker ->
                val label = when (marker.kind) {
                    MarkerKind.OPENING -> "Skip opening"
                    MarkerKind.ENDING -> "Skip ending"
                    else -> "Skip recap"
                }
                Button(enabled = usable && player.isCurrentMediaItemSeekable,
                    onClick = {
                        if (following) watchParty?.intercept(com.ferrex.android.core.playback.PlaybackControl.Seek(marker.endMs.toLong()))
                        else player.seekTo(marker.endMs.toLong())
                    }) { Text(label) }
            }
            val frame = if (spectrumVisible || (showLyrics && lyrics != null)) Modifier.height(132.dp) else Modifier.weight(1f)
            val art = music?.art?.image?.collectAsState()?.value
            val poster = remember(art) { art?.let { android.graphics.drawable.BitmapDrawable(context.resources, it.bitmap) } }
            key(player) { AndroidView(factory = { PlayerView(it).apply {
                this.player = player
                if (stream.playback.video) setShowSubtitleButton(true)
                if (!stream.playback.video) controllerShowTimeoutMs = 0
            } }, modifier = frame.fillMaxWidth(),
                update = {
                    it.useController = !following && foreground && !leaving && !uncertain && !expired
                    if (!stream.playback.video) it.defaultArtwork = poster.takeIf { stream.current() }
                },
                onRelease = { it.player = null }) }
        }
        if (uncertain) FerrexFeedback("Save not confirmed", "Retry sends the same position before saving newer progress.",
            FeedbackKind.WarningToast, toastAlignment = Alignment.TopCenter)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(enabled = !leaving, onClick = { finish() }) {
                Text(if (leaving) "Saving…" else if (uncertain) "Retry save" else "Save and back")
            }
            if (uncertain) TextButton(enabled = !leaving, onClick = back) { Text("Leave without saving") }
        }
    }
}

/** IDs live only through this snapshot. The built-in selector remains
 * available, and changing a track manually never triggers another default. */
private fun ExoPlayer.applyDialogue(code: String, tracks: Tracks): String? {
    val overrides = mutableMapOf<String, TrackSelectionOverride>()
    fun candidates(type: Int) = buildList {
        tracks.groups.forEachIndexed { groupIndex, group ->
            if (group.type != type) return@forEachIndexed
            for (i in 0 until group.length) {
                if (!group.isTrackSupported(i)) continue
                val format = group.getTrackFormat(i)
                if (format.roleFlags and (C.ROLE_FLAG_COMMENTARY or C.ROLE_FLAG_DESCRIBES_VIDEO) != 0) continue
                val key = groupIndex.toString() + "-" + i
                overrides[key] = TrackSelectionOverride(group.mediaTrackGroup, i)
                add(DialogueTrack(key, format.language, format.label,
                    format.selectionFlags and C.SELECTION_FLAG_DEFAULT != 0,
                    format.selectionFlags and C.SELECTION_FLAG_FORCED != 0))
            }
        }
    }
    val choice = selectDialogue(code, candidates(C.TRACK_TYPE_AUDIO), candidates(C.TRACK_TYPE_TEXT)) ?: return null
    val updated = trackSelectionParameters.buildUpon()
    choice.audio?.let { id -> overrides[id]?.let { updated.setOverrideForType(it) } }
    val subtitle = choice.subtitle?.let { overrides[it] }
    updated.setTrackTypeDisabled(C.TRACK_TYPE_TEXT, subtitle == null)
    if (subtitle != null) updated.setOverrideForType(subtitle)
    trackSelectionParameters = updated.build()
    return when {
        choice.missingDialogue -> "Full dialogue subtitles unavailable. Check the track menu."
        choice.missingAudio -> "Preferred audio unavailable. Using another track with subtitles."
        else -> null
    }
}
