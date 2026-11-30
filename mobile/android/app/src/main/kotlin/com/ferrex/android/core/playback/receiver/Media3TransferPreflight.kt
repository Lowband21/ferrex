@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback.receiver

import android.content.Context
import androidx.media3.common.C
import androidx.media3.common.Player
import androidx.media3.exoplayer.analytics.AnalyticsListener
import androidx.media3.exoplayer.video.PlaceholderSurface
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.Media3SessionPlayer
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.PlaybackTrackPreferences
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import okhttp3.OkHttpClient

/** A bounded decoder probe inside the serialized receiver flow. It has no viewing/progress owner or public control surface. */
internal class Media3TransferPreflight(private val context: Context, private val streaming: OkHttpClient, private val now: () -> Long) {
    suspend fun prepare(client: ConnectedCompanionClient, delivery: TransferDelivery, current: () -> Boolean, deadline: Long): WireUuid? {
        if (!current() || now() >= deadline) return null
        val receiver = ReceiverKey(requireNotNull(client.authority.controllerDeviceSessionId), delivery.request.destination.expected.fence.incarnation.value)
        val descriptor = (client.transferPreflight(receiver, delivery) as? CompanionHttpResult.Success)?.value ?: return null
        val stream = (client.silentTransferStream(delivery, descriptor) as? CompanionHttpResult.Success)?.value ?: return null
        if (!current() || now() >= deadline) return null
        return withContext(Dispatchers.Main.immediate) {
            val session = Media3SessionPlayer(context, stream.client(streaming))
            var surface: PlaceholderSurface? = null
            try {
                surface = PlaceholderSurface.newInstanceV17(context, false)
                val player = session.media3
                player.setVideoSurface(surface)
                var audioDecoder = false
                var firstFrame = false
                player.addAnalyticsListener(object : AnalyticsListener {
                    override fun onAudioDecoderInitialized(eventTime: AnalyticsListener.EventTime, decoderName: String,
                        initializedTimestampMs: Long, initializationDurationMs: Long) { audioDecoder = true }
                    override fun onRenderedFirstFrame(eventTime: AnalyticsListener.EventTime, output: Any, renderTimeMs: Long) { firstFrame = true }
                })
                val route = PlaybackRouteContract(descriptor.fileId.value, descriptor.mediaId.id.value,
                    if (descriptor.mediaId.kind == MediaId.Kind.Movie) BrowseMediaType.Movie else BrowseMediaType.Episode, 0.0, false, "")
                session.prepare(com.ferrex.android.core.playback.PreparedPlayback(route, stream.url, 0, 5, playWhenReady = false,
                    trackPreferences = PlaybackTrackPreferences(descriptor.trackPreferences.audioLanguage,
                        descriptor.trackPreferences.subtitleLanguage, descriptor.trackPreferences.subtitlesDisabled), playbackDefaults = stream.playbackDefaults))
                val ready = withTimeoutOrNull(minOf(5_000, (deadline - now()).coerceAtLeast(1))) {
                    while (current() && now() < deadline && player.playerError == null && !player.playWhenReady && !player.isPlaying) {
                        val tracks = player.currentTracks
                        val audio = tracks.isTypeSelected(C.TRACK_TYPE_AUDIO)
                        val video = tracks.isTypeSelected(C.TRACK_TYPE_VIDEO)
                        fun language(type: Int, expected: String?): Boolean = expected == null || tracks.groups.any { group ->
                            group.type == type && (0 until group.length).any { index -> group.isTrackSelected(index) &&
                                com.ferrex.android.core.playback.playbackLanguageMatches(group.getTrackFormat(index).language, expected) }
                        }
                        if (player.playbackState == Player.STATE_READY && (audio || video) && (!audio || audioDecoder) && (!video || firstFrame) &&
                            language(C.TRACK_TYPE_AUDIO, descriptor.trackPreferences.audioLanguage) &&
                            (descriptor.trackPreferences.subtitlesDisabled || language(C.TRACK_TYPE_TEXT, descriptor.trackPreferences.subtitleLanguage)))
                            return@withTimeoutOrNull true
                        delay(10)
                    }
                    false
                } == true
                descriptor.preparationId.takeIf { ready && current() && now() < deadline && !player.playWhenReady && !player.isPlaying }
            } finally { session.release(); surface?.release() }
        }
    }
}
