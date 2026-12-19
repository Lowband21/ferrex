package com.ferrex.android.tv.ui

import androidx.compose.runtime.Composable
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
): Boolean {
    if (
        playbackContract == null || playbackSession == null ||
        playbackTicketTransport == null ||
        playbackStreamUrlFactory == null ||
        streamingHttpClient == null
    ) {
        return false
    }

    val partyOpen = watchParty?.panel?.collectAsState()?.value == true
    val inParty = watchParty?.state?.collectAsState()?.value?.current != null
    PlayerScreen(
        tvDialogVisible = partyOpen,
        session = playbackSession,
        chrome = PlayerChrome.Tv,
        onBack = onBack,
        onChangeServer = onChangeServer,
        onSignOut = onSignOut,
        onOpenDiagnostics = onOpenDiagnostics,
        tvControlsContent = { position, duration, buffered, playing, audio, subtitle, safeFocus,
            back, seekBack, toggle, seekForward, openAudio, openSubtitle, guarded, queue, previous, next, openQueue ->

            TvCompactPlayerControls(position, duration, playing, audio, subtitle, safeFocus,
                back, seekBack, toggle, seekForward, openAudio, openSubtitle,
                channelNext = channelNext?.let { next -> next.copy(next = { guarded(next.next) }) },
                onWatchParty = watchParty?.let { { guarded(it::open) } },
                partyOpen = partyOpen, inParty = inParty,
                queue = queue.takeUnless { inParty }, onPrevious = previous, onNext = next, onQueue = openQueue, bufferedPositionMs = buffered)

        },
    )
    return true
}
