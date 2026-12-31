package com.ferrex.android.tv.ui

import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import com.ferrex.android.ui.components.RemoteDialogFocus
import com.ferrex.android.ui.components.remoteFocusRing
import androidx.compose.runtime.collectAsState
import com.ferrex.android.core.playback.PlaybackProgressReporter
import com.ferrex.android.core.playback.PlaybackResumeProgressProvider
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.PlaybackStreamUrlFactory
import com.ferrex.android.core.playback.PlaybackTicketTransport
import com.ferrex.android.ui.player.PlayerChrome
import com.ferrex.android.ui.player.PlayerScreen
import okhttp3.OkHttpClient

@Composable
internal fun TvHomePlaybackHost(
    playbackContract: PlaybackRouteContract?,
    playbackSession: com.ferrex.android.ui.player.PlaybackSessionViewModel?,
    playbackTicketTransport: PlaybackTicketTransport?,
    playbackStreamUrlFactory: PlaybackStreamUrlFactory?,
    playbackProgressReporter: PlaybackProgressReporter?,
    playbackResumeProgressProvider: PlaybackResumeProgressProvider?,
    streamingHttpClient: OkHttpClient?,
    onBack: () -> Unit,
    onChangeServer: () -> Unit,
    onSignOut: () -> Unit,
    onOpenDiagnostics: () -> Unit,
    channelNext: com.ferrex.android.tv.ui.channels.TvChannelPlayerPresentation? = null,
    watchParty: com.ferrex.android.core.remote.WatchParty? = null,
    placeReturn: com.ferrex.android.ui.player.StoryReturnAction? = null,
): Boolean {
    if (
        playbackSession == null || playbackContract == null && !playbackSession.resting ||
        playbackTicketTransport == null ||
        playbackStreamUrlFactory == null ||
        streamingHttpClient == null
    ) {
        return false
    }

    val partyOpen = watchParty?.panel?.collectAsState()?.value == true
    val inParty = watchParty?.state?.collectAsState()?.value?.current != null
    // Before the queue is attached the compact player may use the board's
    // Next action. Keep its confirmation tied to the original native launch.
    val consequence = channelNext?.confirmation
    var confirmNext by remember(playbackSession, playbackSession.host.launchId, consequence, channelNext?.nextEnabled) {
        mutableStateOf<(() -> Unit)?>(null)
    }
    if (channelNext != null && consequence != null) confirmNext?.let { advance ->
        val cancel = remember { FocusRequester() }
        AlertDialog(onDismissRequest = { confirmNext = null },
            title = { Text(channelNext.nextLabel + "?") },
            text = { Text(consequence) },
            dismissButton = {
                RemoteDialogFocus(true, cancel)
                TextButton({ confirmNext = null }, Modifier.focusRequester(cancel).remoteFocusRing(true)) { Text("Cancel") }
            },
            confirmButton = {
                TextButton({ confirmNext = null; advance() }, Modifier.remoteFocusRing(true)) { Text(channelNext.nextLabel) }
            })
    }
    PlayerScreen(
        tvDialogVisible = partyOpen || confirmNext != null,
        session = playbackSession,
        chrome = PlayerChrome.Tv,
        placeReturn = placeReturn,
        onBack = onBack,
        onChangeServer = onChangeServer,
        onSignOut = onSignOut,
        onOpenDiagnostics = onOpenDiagnostics,
        tvControlsContent = { position, duration, buffered, playing, audio, subtitle, safeFocus,
            back, seekBack, toggle, seekForward, openAudio, openSubtitle, guarded, others, panels ->

            TvCompactPlayerControls(position, duration, playing, audio, subtitle, safeFocus,
                back, seekBack, toggle, seekForward, openAudio, openSubtitle,
                channelNext = channelNext?.let { action ->
                    action.copy(next = {
                        if (consequence == null) guarded(action.next)
                        else guarded { confirmNext = { guarded(action.next) } }
                    })
                },
                onDevices = watchParty?.let { { guarded(it::openDevices) } },
                partyOpen = partyOpen, inParty = inParty,
                queue = others.queue.takeUnless { inParty }, onPrevious = others.previous, onNext = others.next, onQueue = others.open,
                bufferedPositionMs = buffered,
                onQuality = panels.quality, choices = panels.choices, onDetails = panels.details,
                onStory = panels.story?.let { open -> { guarded(open) } },
                onExchange = panels.exchange?.let { replay -> { guarded(replay) } })

        },
    )
    return true
}
