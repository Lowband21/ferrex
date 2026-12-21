@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback.receiver

import androidx.media3.common.C
import androidx.media3.common.Player
import androidx.media3.common.TrackSelectionOverride
import com.ferrex.android.core.playback.ChannelExecutionContext
import com.ferrex.android.core.playback.PlaybackSessionHost
import com.ferrex.android.core.playback.isShortChannelEnd
import com.ferrex.android.core.companion.wire.*
import kotlin.math.roundToInt

/** Canonical actual-player facts. Live and durable projections share track
 * identities, native state and the same confirmed position owner. */
internal data class NativePlaybackFacts(val generation: Long, val state: RuntimeState,
    val position: ConfirmedPosition?, val volume: PlayerVolume?, val audio: List<Track>,
    val subtitles: List<Track>, val selectedAudio: String?, val selectedSubtitle: String?,
    val addresses: Map<String, ReceiverTrackAddress>, val actions: List<ActionKind>,
    val context: PlaybackContext? = null, val observationRevision: Long = 0)

/** One process-local order for actual native facts, shared by every transport projection.
 * Capture calls and transport retries do not advance it when their native facts are unchanged. */
internal class NativePlaybackObservationOwner {
    private var revision = 0L
    private var last: NativePlaybackFacts? = null
    fun stamp(facts: NativePlaybackFacts): NativePlaybackFacts {
        // Native address objects are private lookup handles, not observed playback facts.
        val actual = facts.copy(addresses = emptyMap(), observationRevision = 0)
        if (actual != last) {
            check(revision < Long.MAX_VALUE)
            revision++
            last = actual
        }
        return facts.copy(observationRevision = revision)
    }
}

internal fun PlaybackSessionHost.captureNativePlaybackFacts(confirmed: Boolean = false): NativePlaybackFacts {
    val nativeGeneration = nativeGeneration
    val actual = player.takeIf { playbackAuthorityCurrent }
    val context = context.takeIf { playbackAuthorityCurrent }
    val interrupted = (context as? ChannelExecutionContext)?.interruptedEnd?.takeIf { it.generation == nativeGeneration }
    val state = if (context == null) RuntimeState.Idle else when (actual?.playbackState) {
        Player.STATE_READY -> if (actual.isPlaying) RuntimeState.Playing else if (!actual.playWhenReady) RuntimeState.Paused else RuntimeState.Loading
        // Passive reads can precede the player's end callback. A receiver
        // must never observe a queue boundary for an interrupted delivery.
        Player.STATE_ENDED -> if (context is ChannelExecutionContext &&
            (interrupted != null || isShortChannelEnd(actual.currentPosition, actual.duration))) RuntimeState.Failed else RuntimeState.Ended
        Player.STATE_IDLE -> if (actual.playerError != null) RuntimeState.Failed else RuntimeState.Loading
        else -> RuntimeState.Loading
    }
    val position = receiverActualPositions.retained(nativeGeneration).let { previous ->
        // A decoder reset can snap the clock to the duration after the
        // failure. Keep the last confirmed native reading in that case.
        if (confirmed && actual != null && context != null && actual.playbackState in setOf(Player.STATE_READY, Player.STATE_ENDED) &&
            (interrupted == null || actual.currentPosition == interrupted.positionMs))
            receiverActualPositions.sampled(nativeGeneration, actual.currentPosition.coerceAtLeast(0), actual.duration.takeIf { it >= 0 && it != C.TIME_UNSET })
        else previous
    }.takeIf { context != null }
        val commands = actual?.availableCommands
        fun available(command: Int) = commands?.contains(command) == true
        val tracks = mutableMapOf<String, ReceiverTrackAddress>()
        fun trackList(type: Int): List<Track> {
            if (!available(Player.COMMAND_GET_TRACKS)) return emptyList()
            val result = mutableListOf<Track>()
            actual!!.currentTracks.groups.forEachIndexed { groupIndex, group ->
                if (group.type == type) for (trackIndex in 0 until group.length) {
                    if (!group.isTrackSupported(trackIndex) || result.size >= 64) continue
                    val format = group.getTrackFormat(trackIndex)
                    // The complete current native address belongs to this generation, never a title/media surrogate.
                    val digest = receiverSha256((group.mediaTrackGroup.id + ":" + format.toString()).toByteArray()).take(24)
                    val id = "$nativeGeneration:$type:$groupIndex:$trackIndex:$digest"
                    fun text(value: String, limit: Int) = value.filterNot(Char::isISOControl).take(limit).ifEmpty { "Track ${trackIndex + 1}" }
                    result += Track(id, text(format.label ?: format.language ?: "Track ${trackIndex + 1}", 64), format.language?.let { text(it, 8) })
                    tracks[id] = ReceiverTrackAddress(type, groupIndex, trackIndex, TrackSelectionOverride(group.mediaTrackGroup, trackIndex))
                }
            }
            return result
        }
        val audio = trackList(C.TRACK_TYPE_AUDIO); val subtitle = trackList(C.TRACK_TYPE_TEXT)
        fun selected(list: List<Track>): String? = list.firstOrNull { track ->
            val address = tracks.getValue(track.id)
            actual!!.currentTracks.groups[address.group].isTrackSelected(address.track)
        }?.id

    val actions = buildList {
        if (context != null && actual != null && state in setOf(RuntimeState.Playing, RuntimeState.Paused)) {
            if (available(Player.COMMAND_PLAY_PAUSE)) { add(ActionKind.Play); add(ActionKind.Pause) }
            if (position != null && available(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM)) add(ActionKind.Seek)
            if (available(Player.COMMAND_GET_VOLUME) && available(Player.COMMAND_SET_VOLUME)) { add(ActionKind.SetVolume); add(ActionKind.SetMuted) }
            if (available(Player.COMMAND_SET_TRACK_SELECTION_PARAMETERS)) {
                if (audio.isNotEmpty()) add(ActionKind.SelectAudio)
                if (subtitle.isNotEmpty()) add(ActionKind.SelectSubtitle)
            }
        }
    }
    return receiverNativeObservations.stamp(NativePlaybackFacts(nativeGeneration, state, position,
        actual?.volume?.takeIf { available(Player.COMMAND_GET_VOLUME) }?.let { PlayerVolume((it * 1000).roundToInt().coerceIn(0, 1000), muted) },
        audio, subtitle, selected(audio), selected(subtitle), tracks, actions, context?.toReceiverWireContext()))
}
