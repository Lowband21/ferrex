package com.ferrex.android.ui.player

import androidx.compose.foundation.layout.*
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.media3.common.Player
import com.ferrex.android.BuildConfig
import com.ferrex.android.core.companion.CompanionDisplay
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.playback.PlaybackQueueArtwork
import com.ferrex.android.ui.companion.*
import com.ferrex.android.ui.components.FerrexAsyncImage
import com.ferrex.android.ui.components.FerrexCompactMissingPoster
import com.ferrex.android.ui.components.FerrexDialogSystemBars
import com.ferrex.android.ui.theme.ModernBrowseTheme as T
import com.ferrex.presentation.core.Queue
import com.ferrex.presentation.core.QueueEntry
import kotlinx.coroutines.delay

/** One modal over the video. The attached Media3 player and live roster remain the only control owners. */
@OptIn(ExperimentalMaterial3Api::class, androidx.compose.ui.ExperimentalComposeUiApi::class)
@Composable
internal fun LocalNowPlayingSheet(
    player: Player,
    queue: Queue?,
    display: CompanionDisplay?,
    artwork: PlaybackQueueArtwork?,
    current: () -> Boolean,
    onDismiss: () -> Unit,
    onOpenQueue: () -> Unit,
    channelTitle: String? = null,
    devices: (@Composable (current: () -> Boolean) -> Unit)?,
) {
    CompanionTheme {
        ModalBottomSheet(
            onDismissRequest = onDismiss,
            sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
            sheetMaxWidth = 920.dp,
            dragHandle = null,
            containerColor = T.Canvas,
            contentColor = T.Text,
        ) {
            FerrexDialogSystemBars()
            PhoneNowPlayingLayout(
                onCollapse = onDismiss,
                destinations = devices?.let { list -> { list(current) } },
                modifier = Modifier.windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal + WindowInsetsSides.Top))
                    .semantics { testTagsAsResourceId = BuildConfig.DEBUG }.testTag("local-now-playing"),
            ) {
                if (channelTitle == null) {
                    LocalPlaybackControls(player, queue, display, artwork, current, onOpenQueue)
                } else {
                    // Keep channel navigation in its own lineup. A handoff
                    // retains the channel and its current occurrence.
                    NowPlayingIdentity(channelTitle, display?.title, "Channel on this phone", "phone")
                    if (queue != null) NowPlayingQueue(queue) { if (current()) onOpenQueue() }
                }
            }
        }
    }
}

@Composable
private fun LocalPlaybackControls(player: Player, queue: Queue?, display: CompanionDisplay?,
    artwork: PlaybackQueueArtwork?, current: () -> Boolean, onOpenQueue: () -> Unit) {
    val entry = queue?.entries?.firstOrNull { it.isCurrent }
    val title = display?.title ?: entry?.item?.title ?: queue?.facts?.title ?: "Video"
    val subtitle = display?.subtitle ?: entry?.item?.subtitle
    var playWhenReady by remember(player) { mutableStateOf(player.playWhenReady) }
    var state by remember(player) { mutableIntStateOf(player.playbackState) }
    var commands by remember(player) { mutableStateOf(player.availableCommands) }
    DisposableEffect(player) {
        val listener = object : Player.Listener {
            override fun onEvents(player: Player, events: Player.Events) {
                playWhenReady = player.playWhenReady
                state = player.playbackState
                commands = player.availableCommands
            }
        }
        player.addListener(listener)
        onDispose { player.removeListener(listener) }
    }
    Column(Modifier.fillMaxWidth()) {
        val output = when {
            state == Player.STATE_ENDED -> "Finished on this phone"
            !playWhenReady -> "Paused on this phone"
            state == Player.STATE_BUFFERING -> "Buffering on this phone"
            else -> "Playing on this phone"
        }
        NowPlayingIdentity(title, subtitle, output, "phone",
            artwork = if (entry?.imageKey() != null && artwork != null) {
                { modifier -> CurrentPoster(entry, artwork, modifier) }
            } else null)
        key(player, queue?.facts?.currentKey) {
            LocalProgress(player, current, commands.contains(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM))
        }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly,
            verticalAlignment = Alignment.CenterVertically) {
            val navigation = queue?.takeIf { it.canPrevious || it.canNext }
            if (navigation != null) {
                CompanionIconButton("previous", navigation.previousLabel,
                    enabled = navigation.canPrevious && commands.contains(Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM),
                    modifier = Modifier.size(52.dp).testTag("local-previous")) {
                    if (current()) player.seekToPreviousMediaItem()
                }
            } else NowPlayingSkip(-player.seekBackIncrement / 1000, commands.contains(Player.COMMAND_SEEK_BACK),
                Modifier.testTag("local-back")) { if (current()) player.seekBack() }
            NowPlayingToggle(playWhenReady && state != Player.STATE_ENDED,
                commands.contains(Player.COMMAND_PLAY_PAUSE), Modifier.testTag("local-toggle")) {
                if (current()) {
                    if (player.playWhenReady && player.playbackState != Player.STATE_ENDED) player.pause() else player.play()
                }
            }
            if (navigation != null) {
                CompanionIconButton("next", navigation.nextLabel,
                    enabled = navigation.canNext && commands.contains(Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM),
                    modifier = Modifier.size(52.dp).testTag("local-next")) {
                    if (current()) player.seekToNextMediaItem()
                }
            } else NowPlayingSkip(player.seekForwardIncrement / 1000, commands.contains(Player.COMMAND_SEEK_FORWARD),
                Modifier.testTag("local-forward")) { if (current()) player.seekForward() }
        }
        if (queue != null) NowPlayingQueue(queue) { if (current()) onOpenQueue() }
    }
}

@Composable
private fun LocalProgress(player: Player, current: () -> Boolean, canSeek: Boolean) {
    var position by remember { mutableLongStateOf(player.currentPosition) }
    var duration by remember { mutableLongStateOf(player.duration) }
    LaunchedEffect(player) {
        while (true) {
            position = player.currentPosition
            duration = player.duration
            delay(500)
        }
    }
    NowPlayingProgress(position, duration, "Seek on this phone", canSeek, Modifier.testTag("local-seek")) {
        if (current() && player.isCommandAvailable(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM)) {
            player.seekTo(it)
            position = player.currentPosition
        }
    }
}

@Composable
private fun CurrentPoster(entry: QueueEntry, artwork: PlaybackQueueArtwork, modifier: Modifier) {
    val image = entry.imageKey() ?: return
    // The queue publishes progress frequently. Resolve just this artwork once for the current loader.
    var resolution by remember(image, artwork.imageLoader) { mutableStateOf<ImageResolution?>(null) }
    LaunchedEffect(image, artwork.imageLoader) { resolution = artwork.resolve(listOf(image))[image] }
    if (resolution is ImageResolution.Ready) FerrexAsyncImage(resolution, artwork.imageLoader, null, modifier)
    else FerrexCompactMissingPoster(modifier)
}
