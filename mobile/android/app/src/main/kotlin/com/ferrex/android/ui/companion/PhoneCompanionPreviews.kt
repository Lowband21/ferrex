package com.ferrex.android.ui.companion

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.tooling.preview.Preview
import com.ferrex.android.core.companion.*

/** Authored display fixtures only. These previews never bind a client, select a device or play. */
private fun previewPresentation() = PhoneCompanionPresentation(
    destination = "Living room", destinationStatus = DestinationStatus.Selected,
    title = "The extraordinary, very long episode title", subtitle = "Example series · S02 E03",
    status = "Playing", observedPositionMillis = 1_938_000, observationAgeMillis = 1000,
    controls = setOf(CompanionCapability.Pause, CompanionCapability.Seek, CompanionCapability.NextEpisode,
        CompanionCapability.Volume, CompanionCapability.Mute, CompanionCapability.AudioTrack, CompanionCapability.SubtitleTrack,
        CompanionCapability.PlayNext, CompanionCapability.MoveOneOff, CompanionCapability.RemoveOneOff, CompanionCapability.Transfer),
    nextLabel = "Next episode", oneOffs = listOf(CompanionOneOff("preview-only-entry", "A one-off movie")),
    audioTracks = listOf(CompanionTrack("preview-only-audio", "English", true)),
    subtitleTracks = listOf(CompanionTrack("preview-only-subtitle", "English", false)), operationStatus = null, problem = null,
    continuation = CompanionContinuation.PersonalChannel, playbackStatus = CompanionPlaybackStatus.Playing,
    durationMillis = 6_000_000, volume = .45f, muted = false, sessionId = "preview-only-session", next = CompanionNext.Episode,
    platform = CompanionPlatform.AndroidTv,
)

@Preview(name = "1080×2400 · 480dpi · missing artwork", device = "spec:width=1080px,height=2400px,dpi=480")
@Preview(name = "1440×3120 · 560dpi · missing artwork", device = "spec:width=1440px,height=3120px,dpi=560")
@Composable private fun NowPlayingPreview() {
    PhoneNowPlaying(previewPresentation(), {}, {}, {}, {}, {}, {}, {})
}

@Preview(name = "Large text · stale · long identity", device = "spec:width=1080px,height=2400px,dpi=480", fontScale = 1.5f)
@Composable private fun StaleNowPlayingPreview() {
    PhoneNowPlaying(previewPresentation().copy(destination = "The living room television with a long device name",
        status = "Last observed", controls = emptySet(), observationAgeMillis = 120_000,
        operationStatus = CompanionOperationStatus.Unknown, operationId = "preview-only-operation"), {}, {}, {}, {}, {}, {}, {})
}

@Preview(name = "Compact playback strip", widthDp = 360, heightDp = 100)
@Composable private fun PlaybackStripPreview() {
    PhoneCompanionStrip(previewPresentation(), {}, {}, {}, Modifier.fillMaxWidth())
}
