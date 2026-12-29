@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.ui.player

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexFeedbackHost
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.TrackGroup
import androidx.media3.common.TrackSelectionOverride
import androidx.media3.common.Tracks
import androidx.media3.datasource.DataSource
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.ProgressiveMediaSource
import androidx.media3.ui.PlayerView
import androidx.media3.ui.SubtitleView
import com.ferrex.android.core.playback.SavedStoryEdit
import com.ferrex.android.core.playback.StoryDataSource
import com.ferrex.android.core.playback.StoryMode
import com.ferrex.android.core.playback.StoryMoment
import com.ferrex.android.core.playback.StoryReader
import com.ferrex.android.core.playback.StorySceneStart
import com.ferrex.android.core.playback.StorySession
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.components.RemoteDialogFocus
import com.ferrex.android.ui.components.STORY_ERASE_WARNING
import com.ferrex.android.ui.components.STORY_OPT_IN
import com.ferrex.android.ui.components.StoryCardPreference
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import java.util.Locale

/** No process-wide replay session. A different surface, parent generation,
 * control owner or login must obtain its own source proof. */
@Composable
internal fun rememberStory(
    session: PlaybackSessionViewModel, attachment: Long?, parent: Player, videoOnly: Boolean,
): StorySession? {
    val host = session.host
    val route = session.activeRoute ?: return null
    if (attachment == null || videoOnly) return null
    val scope = rememberCoroutineScope()
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val context = LocalContext.current.applicationContext
    val display = remember(context) { StoryCardPreference(context) }
    val generation = host.nativeGeneration
    val controls = host.controlGeneration
    var playerNotice by remember(route, generation) { mutableStateOf<String?>(null) }
    playerNotice?.let { FerrexFeedback(it, kind = FeedbackKind.Toast, toastAlignment = Alignment.TopCenter, onDismiss = { playerNotice = null }) }
    val story = remember(host, lifecycle, route, parent, attachment, generation, controls) {
        host.storyConnection(route)?.let { connection ->
            StorySession(connection, parent, scope,
                admitted = {
                    lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED) &&
                        host.controlGeneration == controls && host.admitsStory(attachment, parent, generation)
                },
                rendered = { host.ordinaryRenderingObserved },
                mutation = { host.localMutationSequence },
                shared = { host.sharedPlayback() },
                party = { host.storyRoom() },
                sourcePin = host.storySourcePin,
                initiallyHidden = display.hidden,
                saveHidden = { display.hidden = it },
                playerNotice = { message -> playerNotice = message },
            )
        }
    } ?: return null
    DisposableEffect(story) {
        val visibility = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_PAUSE || event == Lifecycle.Event.ON_STOP) story.interrupt()
        }
        lifecycle.addObserver(visibility)
        parent.addListener(story)
        host.storyScreen = story
        onDispose {
            if (host.storyScreen === story) host.storyScreen = null
            lifecycle.removeObserver(visibility)
            parent.removeListener(story)
            story.stop()
        }
    }
    LaunchedEffect(story) { story.observe() }
    return story
}

@Composable
internal fun StoryPanel(story: StorySession, tv: Boolean, parent: Player) {
    if (!story.open) return
    if (!tv) story.document?.let { StoryDocumentPicker(story, it) }
    var captions by remember(story, story.playback, story.exchanging) {
        mutableStateOf(story.exchanging || parent.currentTracks.groups.any { it.type == C.TRACK_TYPE_TEXT && it.isSelected })
    }
    // Preserve the TV user's chosen scale across the dialog window.
    val density = LocalDensity.current
    Dialog(
        onDismissRequest = story::back,
        properties = DialogProperties(usePlatformDefaultWidth = false, securePolicy = SecureFlagPolicy.SecureOn),
    ) {
        CompositionLocalProvider(LocalDensity provides density) {
            val reader = story.reader
            FerrexFeedbackHost(tv) {
                if (!story.exchanging) story.message?.let { FerrexFeedback(it, kind = FeedbackKind.WarningToast) }
                Box(Modifier.fillMaxSize().onPreviewKeyEvent { reader == null && story.mediaKey(it.nativeKeyEvent) }) {
                    if (reader != null) {
                        StoryVideo(story, reader, parent, tv, captions) { captions = !captions }
                    } else {
                        Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = .55f)).safeDrawingPadding().imePadding()
                            .padding(14.dp), contentAlignment = Alignment.Center) {
                            Surface(Modifier.widthIn(max = 500.dp).fillMaxWidth(), shape = MaterialTheme.shapes.large) {
                                StoryChoices(story, tv)
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun Modifier.storyFocus(tv: Boolean): Modifier {
    if (!tv) return this
    var focused by remember { mutableStateOf(false) }
    return onFocusChanged { focused = it.isFocused }
        .border(2.dp, if (focused) MaterialTheme.colorScheme.primary else Color.Transparent, MaterialTheme.shapes.extraLarge)
        .padding(3.dp)
}

@Composable
internal fun StoryChoices(story: StorySession, tv: Boolean) {
    if (story.exchanging) {
        ExchangeNotice(story, tv)
        return
    }
    val selected = story.selected
    val starts = story.sceneStarts
    if (selected != null && starts != null && story.canManage && !story.unverified && !story.busy) {
        StoryScenePicker(story, selected, starts, tv)
        return
    }
    val edits = story.edits.takeIf { story.canManage && !story.unverified }
    val scroll = rememberScrollState()
    val writing = story.canManage && story.authoring && !story.unverified
    val review = story.review.takeIf { edits != null }
    val phrases = story.phrases.takeUnless { story.sharing || story.unverified }
    if (story.enabled && !story.sharing && !story.unverified && !story.sourceChanged && !story.confirming &&
        edits == null && !writing && phrases == null && story.document == null
    ) {
        StoryActions(story, tv)
        return
    }
    // Each page has its own safe action. Typing in a field or clearing a
    // notice on the same page must leave the remote where the viewer put it.
    val first = remember(story.busy, story.confirming, story.unverified, story.enabled, story.selected,
        edits, writing, story.cuts, story.draft.start, story.deleting, review, review?.index, phrases != null,
        story.sourceChanged, story.canManage, story.document) { FocusRequester() }
    val initial = Modifier.fillMaxWidth().focusRequester(first).storyFocus(tv)
    val hasAction = story.sourceChanged || story.document == null &&
        (story.busy || story.confirming || story.unverified || story.enabled || story.canManage)
    RemoteDialogFocus(tv && hasAction, first)
    LaunchedEffect(first) { scroll.scrollTo(0) }
    Column(Modifier.verticalScroll(scroll).padding(22.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text(when {
            story.sharing -> "Replay together"
            phrases != null -> "Story threads"
            edits != null || writing -> "My story edits"
            else -> "Story"
        }, style = MaterialTheme.typography.headlineSmall)
        when {
            story.sourceChanged -> {
                Text("This video or your access changed. Reopen the video to use Story again.")
                Button(story::back, initial) { Text(if (story.sharing) "Back to party" else "Back to video") }
            }
            story.document != null -> Text("Choose a document in Files.")
            story.busy -> {
                Text(when {
                    story.sharing && story.together?.phase == "preparing" -> "Preparing the shared replay…"
                    story.sharing -> "Waiting for every screen to choose the same replay…"
                    story.playback != null -> "Saving your place in the edit…"
                    writing -> "Checking the edit…"
                    review?.needsComparison == true -> "Comparing picture and sound…"
                    story.selected != null -> "Preparing your edit…"
                    else -> "Working on your request…"
                })
                CircularProgressIndicator()
                Button(story::back, initial) { Text(if (story.sharing) "Cancel shared replay" else "Back to video") }
            }
            story.confirming -> {
                Text(STORY_ERASE_WARNING)
                Button(story::back, initial) { Text("Keep Story on") }
                OutlinedButton({ story.settings(false) }, Modifier.fillMaxWidth().storyFocus(tv).testTag("story:erase")) {
                    Text("Turn off and delete", color = MaterialTheme.colorScheme.error)
                }
            }
            else -> {

                when {
                    story.unverified -> {
                        Text(if (story.reportFailed) "Couldn’t save the last few seconds. Check your connection, verify Story and play a little more."
                            else "Recording is paused until this player can verify your Story setting.")
                        Button({ story.settings(null) }, initial) { Text("Check Story status") }
                    }
                    !story.enabled && story.canManage -> {
                        Text(STORY_OPT_IN)
                        if (tv) Button(story::back, initial) { Text("Not now") }
                        Button({ story.settings(true) }, (if (tv) Modifier.fillMaxWidth().storyFocus(tv) else initial)
                            .testTag("story:enable")) { Text("Turn on Story") }
                        if (story.pauseSupported) StoryVisibility(story, tv)
                    }
                    !story.enabled -> Text("Story is off for this account.")
                    story.sharing -> {
                        Text("The party stays paused. Choose the same replay on every screen within 45 seconds. Only scenes everyone has watched can play. Leaving ends the replay for everyone.")
                        Button(story::back, initial) { Text("Back to party") }
                        OutlinedButton({ story.preview(StoryMode.Callback) },
                            Modifier.fillMaxWidth().storyFocus(tv).testTag("story:together-callback")) {
                            Text("Show us why")
                        }
                        OutlinedButton({ story.preview(StoryMode.Recap) },
                            Modifier.fillMaxWidth().storyFocus(tv).testTag("story:together-recap")) {
                            Text("Catch us up")
                        }
                    }
                    phrases != null -> {
                        if (story.message == null) {
                            Text(if (phrases.isEmpty()) "No recurring phrases found in the parts you’ve watched."
                                else "Choose a phrase to replay where it came up in the parts you’ve watched.")
                        }
                        Button(story::back, initial) { Text("Back to Story") }
                        phrases.forEach { phrase ->
                            OutlinedButton({ story.followPhrase(phrase) }, Modifier.fillMaxWidth().storyFocus(tv)) {
                                Text(phrase)
                            }
                        }
                    }
                    writing -> StoryAuthoring(story, initial, tv)
                    review != null -> StoryReviewChoices(story, review, initial)
                    edits != null -> StoryEditChoices(story, initial, tv)
                }
                if (edits == null && !writing && !story.sharing && phrases == null) TextButton(
                    story::back, Modifier.fillMaxWidth().storyFocus(tv),
                ) { Text("Back to video") }
            }
        }
    }
}

internal fun storyTime(ms: Long): String {
    val seconds = ms / 1_000
    return if (seconds >= 3_600) String.format(Locale.ROOT, "%d:%02d:%02d", seconds / 3_600, seconds / 60 % 60, seconds % 60)
        else String.format(Locale.ROOT, "%d:%02d", seconds / 60, seconds % 60)
}

internal fun storyOrigin(moment: StoryMoment): String {
    val owner = if (moment.season == null) "Earlier" else "S${moment.season} E${moment.episode}"
    return "$owner · ${storyTime(moment.source).padStart(5, '0')}"
}

internal fun sceneStartLabel(row: StorySceneStart): String {
    val episode = if (row.season == null) "" else " · S${row.season} E${row.episode}"
    return "Scene ${row.ordinal} · ${storyTime(row.offset)}$episode"
}

@Composable
private fun StoryScenePicker(
    story: StorySession, selected: SavedStoryEdit, rows: List<StorySceneStart>, tv: Boolean,
) {
    val first = remember { FocusRequester() }
    LaunchedEffect(tv) { if (tv) runCatching { first.requestFocus() } }
    Column(Modifier.padding(horizontal = 22.dp)) {
        // Back is always reachable, including while the lazy list is still
        // being measured. A second OK press must never open unseen material.
        Button(story::back, Modifier.padding(vertical = 10.dp).fillMaxWidth().focusRequester(first)
            .storyFocus(tv).testTag("story:close-scenes")) { Text("Back to edit") }
        LazyColumn(contentPadding = PaddingValues(bottom = 22.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            item {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text("Play from a scene", style = MaterialTheme.typography.headlineSmall)
                    Text(selected.name, style = MaterialTheme.typography.titleMedium)
                    Text("Choose where to start this full edit. It may show scenes you haven’t watched. Your place is saved separately from the original video.")

                }
            }
            items(rows, key = { it.ordinal }) { row ->
                OutlinedButton(
                    { story.playScene(selected, row) },
                    Modifier.fillMaxWidth().storyFocus(tv).testTag("story:scene-${row.ordinal}"),
                ) { Text(sceneStartLabel(row)) }
            }
        }
    }
}

@Composable
private fun StoryEditChoices(story: StorySession, initial: Modifier, tv: Boolean) {
    val selected = story.selected
    if (selected != null) {
        Text(selected.name, style = MaterialTheme.typography.titleMedium)
        if (story.deleting) {
            Text("Delete this edit and its separate progress from your account on every device?")
            Button(story::back, initial) { Text("Keep edit") }
            OutlinedButton({ story.delete(selected) }, Modifier.fillMaxWidth().storyFocus(tv)) {
                Text("Delete edit", color = MaterialTheme.colorScheme.error)
            }
            return
        }
        if (selected.duration > 0)
            Text("This full edit may show scenes you haven’t watched. Your place is saved separately. The original video and its watch progress stay where you left them.")
        if (selected.links > 0)
            Text("Show me why can use these callbacks only after you’ve watched the required scenes.")
        // An extra OK press after selecting a row may only go back.
        Button(story::back, initial) { Text("Back to my edits") }
        if (selected.canResume) OutlinedButton(
            { story.playEdit(selected, resume = true) },
            Modifier.fillMaxWidth().storyFocus(tv).testTag("story:resume-edit"),
        ) { Text("Resume at ${storyTime(selected.position)}") }
        if (selected.duration > 0) OutlinedButton(
            { story.playEdit(selected, resume = false) },
            Modifier.fillMaxWidth().storyFocus(tv).testTag("story:play-edit"),
        ) { Text(if (selected.position > 0) "Play from the beginning" else "Play full edit") }
        if (selected.duration > 0) OutlinedButton(
            { story.browseScenes(selected) },
            Modifier.fillMaxWidth().storyFocus(tv).testTag("story:scenes"),
        ) { Text("Play from a scene") }
        if (!tv) {
            Text("The file contains work IDs, video hashes and timings. Share it only with people you trust.")
            OutlinedButton({ story.requestExport(selected) }, Modifier.fillMaxWidth()) { Text("Export instructions") }
        }
        TextButton({ story.askDelete(selected) }, Modifier.fillMaxWidth().storyFocus(tv)) { Text("Delete edit…") }
    } else {
        val edits = story.edits.orEmpty()
        Button(story::back, initial) { Text("Back to Story") }
        OutlinedButton(story::composeEdit, Modifier.fillMaxWidth().storyFocus(tv).testTag("story:compose")) {
            Text(if (story.draft.scenes.isEmpty() && story.draft.start == null) "New edit" else "Continue edit")
        }
        if (!tv) {
            OutlinedButton(story::requestImport, Modifier.fillMaxWidth()) { Text("Import instructions") }
            Text("Your server checks the file’s instructions against your library before you choose to save.",
                style = MaterialTheme.typography.bodySmall)
        }
        if (edits.isEmpty()) Text("No saved edits for this video.")
        for (edit in edits) {
            OutlinedButton({ story.select(edit) }, Modifier.fillMaxWidth().storyFocus(tv)) {
                val duration = storyTime(edit.duration)
                val label = when {
                    edit.duration == 0L -> "Callbacks only"
                    edit.canResume -> "${storyTime(edit.position)} of $duration"
                    edit.position == edit.duration -> "Finished · $duration"
                    else -> duration
                }
                Text("${edit.name} · $label", maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

/** A bounded MP4 has its own decoder. Never attach it to the service,
 * queue, remote output, PiP host, watch journal or ordinary controls. */
@Composable
private fun StoryVideo(
    story: StorySession, reader: StoryReader, parent: Player, tv: Boolean, captions: Boolean, toggleCaptions: () -> Unit,
) {
    val context = LocalContext.current
    val edit = story.playback
    val player = remember(edit ?: reader) {
        runCatching {
            val renderers = DefaultRenderersFactory(context).setEnableDecoderFallback(true)
            ExoPlayer.Builder(context, renderers).build()
        }.getOrNull()
    }
    if (player == null) {
        LaunchedEffect(reader) { story.ended(reader, failed = true) }
        return
    }
    val group = remember(reader) { story.together }
    val exchange = remember(reader) { story.exchanging }
    val scenes = !exchange && group == null && edit == null && reader.reel.moments.isNotEmpty()
    var waitingForText by remember(reader) { mutableStateOf(exchange) }
    var playing by remember(reader) { mutableStateOf(group == null) }
    var buffering by remember(reader) { mutableStateOf(true) }
    var subtitle by remember(reader) { mutableStateOf<TrackGroup?>(null) }
    val first = remember(player, waitingForText) { FocusRequester() }
    // An edit reuses the decoder. Keep the idle timer running through
    // checkpointing and short buffers between its windows.
    var autoHide by remember(player) { mutableStateOf(false) }
    fun finish(failed: Boolean) {
        if (story.reader !== reader) return
        player.pause()
        story.ended(reader, failed)
    }
    fun sample(paused: Boolean) {
        if (story.playback != null && player.playbackState == Player.STATE_READY) {
            story.sampleEdit(reader, player.currentPosition, paused)
        }
    }
    // A full edit keeps one decoder and surface across checkpointed
    // windows. Only the bounded data source and its listener change.
    DisposableEffect(player) { onDispose { player.release() } }
    DisposableEffect(player, reader) {
        val listener = object : Player.Listener {
            private var rendered = false
            private fun motion() {
                autoHide = true
                story.playedFrame(reader)
            }
            override fun onRenderedFirstFrame() {
                rendered = true
                if (player.isPlaying) motion()
            }
            override fun onIsPlayingChanged(isPlaying: Boolean) {
                if (isPlaying && rendered) motion()
            }
            override fun onPlayerError(error: PlaybackException) = finish(true)
            override fun onTracksChanged(tracks: Tracks) {
                subtitle = tracks.groups.firstOrNull {
                    it.type == C.TRACK_TYPE_TEXT && it.length > 0 && it.isTrackSupported(0)
                }?.mediaTrackGroup
                // Do not let the first line run past while the caption
                // override is still being installed on this child decoder.
                if (waitingForText && tracks.groups.any { it.type == C.TRACK_TYPE_TEXT && it.isSelected }) {
                    waitingForText = false
                    if (!story.startCaptioned(reader, player)) finish(true)
                }
            }
            override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
                playing = playWhenReady
                if (!playing && player.playbackState != Player.STATE_ENDED) autoHide = false
                if (!playing && (reason == Player.PLAY_WHEN_READY_CHANGE_REASON_AUDIO_BECOMING_NOISY ||
                        reason == Player.PLAY_WHEN_READY_CHANGE_REASON_AUDIO_FOCUS_LOSS)
                ) story.externalInterruption(reader)
                if (!playing) sample(true)
            }
            override fun onPlaybackSuppressionReasonChanged(playbackSuppressionReason: Int) {
                if (playbackSuppressionReason != Player.PLAYBACK_SUPPRESSION_REASON_NONE)
                    story.externalInterruption(reader)
            }
            override fun onPlaybackStateChanged(playbackState: Int) {
                buffering = playbackState == Player.STATE_BUFFERING
                if (playbackState == Player.STATE_ENDED) finish(false)
            }
        }
        if (!exchange) story.attachDecoder(reader, player)
        player.addListener(listener)
        try {
            player.volume = parent.volume.coerceIn(0f, 1f)
            player.setAudioAttributes(AudioAttributes.DEFAULT, true)
            player.setHandleAudioBecomingNoisy(true)
            val media = MediaItem.Builder().setUri(StoryDataSource.URI).setMimeType(MimeTypes.VIDEO_MP4).build()
            val source = ProgressiveMediaSource.Factory(DataSource.Factory { StoryDataSource(reader) })
                .createMediaSource(media)
            player.setMediaSource(source)
            player.prepare()
            if (group == null && !exchange) player.play()
        } catch (_: Exception) {
            finish(true)
        }
        onDispose {
            story.detachDecoder(reader)
            reader.close()
            player.removeListener(listener)
        }
    }
    LaunchedEffect(reader) {
        if (group != null) {
            story.synchronize(reader, player)
            return@LaunchedEffect
        }
        while (isActive && story.playback != null) {
            if (player.isPlaying || !player.playWhenReady) sample(!player.playWhenReady)
            delay(500)
        }
    }
    // The edit may carry one subtitle track made from complete played
    // lines. Selection here must never change the original track intent.
    LaunchedEffect(player, subtitle, captions) {
        val text = subtitle ?: return@LaunchedEffect
        player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
            .clearOverridesOfType(C.TRACK_TYPE_TEXT)
            .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, !captions)
            .apply { if (captions) setOverrideForType(TrackSelectionOverride(text, 0)) }
            .build()
    }
    LaunchedEffect(reader, waitingForText) {
        if (waitingForText) {
            delay(12_000)
            if (waitingForText) finish(true)
        }
    }
    // A buffered or paused edit is still subject to revocation.
    LaunchedEffect(reader) {
        while (isActive) {
            delay(3_000)
            try {
                withContext(Dispatchers.IO) { reader.range(0, 0) }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                finish(true)
                break
            }
        }
    }
    var showSpinner by remember(player) { mutableStateOf(edit == null) }
    LaunchedEffect(buffering || story.busy) {
        if (buffering || story.busy) {
            if (edit != null) delay(350)
            showSpinner = true
        } else showSpinner = false
    }
    StoryReplayControls(tv, autoHide, first, story::mediaKey, quietStart = exchange) { visible ->
        AndroidView(
            factory = { PlayerView(it).apply {
                useController = false
                setKeepContentOnPlayerReset(edit != null)
            } },
            update = {
                it.player = player
                it.keepScreenOn = playing || group != null
                it.subtitleView?.setBottomPaddingFraction(if (visible) .26f else SubtitleView.DEFAULT_BOTTOM_PADDING_FRACTION)
            },
            onRelease = { it.player = null },
            modifier = Modifier.fillMaxSize(),
        )
        if (showSpinner || waitingForText) CircularProgressIndicator(Modifier.align(Alignment.Center))
        if (!visible) return@StoryReplayControls
        // Observe scene boundaries only while the focus targets are attached.
        var origin by remember(reader) { mutableStateOf<StoryMoment?>(null) }
        var nextEnabled by remember(reader) { mutableStateOf(false) }
        var nextFocused by remember(reader) { mutableStateOf(false) }
        if (scenes) LaunchedEffect(reader) {
            while (isActive && story.reader === reader) {
                val at = player.currentPosition
                val moment = reader.reel.momentAt(at)
                origin = moment
                val available = reader.reel.sceneTarget(at, player.duration, true) != null
                if (tv && nextFocused && !available) first.requestFocus()
                nextEnabled = available
                // Wake at each exclusive boundary, including short scenes.
                delay(if (player.isPlaying && moment != null) (moment.until - at).coerceIn(16, 250) else 150L)
            }
        }
        val label = when {
            group != null && !playing -> if (group.phase == "playing") "Starting together…" else "Waiting for every screen to load…"
            edit != null -> "${storyTime(edit.position)} / ${storyTime(edit.edit.duration)}"
            waitingForText -> "Loading captions…"
            exchange -> "Back to ${storyTime(story.pausedAt)} after replay"
            else -> origin?.let(::storyOrigin)
        }
        Row(Modifier.align(Alignment.TopCenter).fillMaxWidth().safeDrawingPadding().padding(12.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.weight(1f)) {
                if (label != null) Text(label, Modifier.background(Color.Black.copy(alpha = .75f)).padding(8.dp),
                    color = Color.White, maxLines = 3, overflow = TextOverflow.Ellipsis)
            }
            if (subtitle != null && !waitingForText) Button(toggleCaptions, Modifier.storyFocus(tv)) {
                Text(if (captions) "Captions on" else "Captions off")
            }
        }
        Row(Modifier.align(Alignment.BottomCenter).safeDrawingPadding().padding(6.dp),
            horizontalArrangement = Arrangement.spacedBy(if (scenes) 2.dp else 10.dp)) {
            if (waitingForText) {
                Button(story::back, Modifier.focusRequester(first).storyFocus(tv)) { Text("Cancel") }
            } else if (group != null) {
                Button(story::back, Modifier.focusRequester(first).storyFocus(tv)) { Text("End shared replay") }
            } else if (exchange && !tv) {
                StorySceneButton(if (playing) "pause" else "play", if (playing) "Pause" else "Play",
                    tv, Modifier.focusRequester(first)) { if (playing) player.pause() else player.play() }
                StorySceneButton("back", "Return to video", tv, click = story::back)
            } else if (scenes) {
                StorySceneButton("previous-scene", "Previous scene", tv) { story.seekScene(false) }
                StorySceneButton(if (playing) "pause" else "play", if (playing) "Pause" else "Play",
                    tv, Modifier.focusRequester(first)) { if (playing) player.pause() else player.play() }
                StorySceneButton("next-scene", "Next scene", tv,
                    Modifier.onFocusChanged { nextFocused = it.isFocused }, enabled = nextEnabled) { story.seekScene(true) }
                StorySceneButton("back", "Return to video", tv, click = story::back)
            } else {
                Button({ if (!story.busy) { if (playing) player.pause() else player.play() } },
                    Modifier.focusRequester(first).storyFocus(tv)) {
                    Text(if (story.busy) "Loading…" else if (playing) "Pause" else "Play")
                }
                Button({ sample(true); player.pause(); story.back() }, Modifier.storyFocus(tv)) { Text("Return to video") }
            }
        }
    }
}

@Composable
private fun StorySceneButton(
    icon: String, label: String, tv: Boolean, modifier: Modifier = Modifier, enabled: Boolean = true, click: () -> Unit,
) {
    FilledTonalIconButton(onClick = click, enabled = enabled,
        modifier = modifier.size(48.dp).storyFocus(tv).semantics { contentDescription = label }) {
        BrowseIcon(icon, size = 22.dp, tint = LocalContentColor.current)
    }
}
