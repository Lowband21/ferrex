@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.content.Context
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.media.Spatializer
import android.os.Handler
import android.os.Looper
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.TrackGroup
import androidx.media3.exoplayer.RendererCapabilities
import androidx.media3.exoplayer.trackselection.DefaultTrackSelector
import androidx.media3.exoplayer.trackselection.ExoTrackSelection
import androidx.media3.exoplayer.trackselection.MappingTrackSelector.MappedTrackInfo
import com.ferrex.presentation.core.*
import com.ferrex.presentation.ffi.resolvePlaybackAudioRole
import com.ferrex.presentation.ffi.selectPlaybackTracks

/** Runs before renderers start. Native explicit overrides are applied by Media3 after this policy. */
internal class FerrexTrackSelector(context: Context,
    private val outputFit: ((Format) -> AudioOutputFit)? = null,
) : DefaultTrackSelector(context) {
    private val output = AndroidAudioOutput(context.applicationContext)
    @Volatile private var defaults: PlaybackDefaults? = null
    @Volatile private var transferred: PlaybackTrackPreferences? = null
    private val manager = context.getSystemService(AudioManager::class.java)
    private val routeChanges = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>) = invalidate()
        override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) = invalidate()
    }
    // Media3's own spatializer invalidation intentionally excludes TVs. Our policy does not.
    private val spatializerChanges = if (Build.VERSION.SDK_INT >= 32) SpatializerChanges(manager, ::invalidate) else null
    init { manager.registerAudioDeviceCallback(routeChanges, Handler(Looper.getMainLooper())) }

    fun prepare(defaults: PlaybackDefaults?, preferences: PlaybackTrackPreferences?) {
        this.defaults = defaults
        transferred = preferences
        invalidate()
    }

    override fun release() {
        manager.unregisterAudioDeviceCallback(routeChanges)
        spatializerChanges?.close()
        super.release()
    }

    override fun selectAllTracks(info: MappedTrackInfo, supports: Array<Array<IntArray>>,
        mixed: IntArray, params: Parameters): Array<ExoTrackSelection.Definition?> {
        val definitions = super.selectAllTracks(info, supports, mixed, params)
        val configuration = defaults ?: return definitions // Older servers retain native defaults.
        data class Address(val renderer: Int, val groupIndex: Int, val group: TrackGroup, val track: Int, val format: Format, val playable: Boolean) {
            val id get() = "$renderer:$groupIndex:$track"
        }
        val audio = mutableListOf<Address>()
        val text = mutableListOf<Address>()
        for (renderer in 0 until info.rendererCount) {
            val type = info.getRendererType(renderer)
            if (type != C.TRACK_TYPE_AUDIO && type != C.TRACK_TYPE_TEXT) continue
            val groups = info.getTrackGroups(renderer)
            for (groupIndex in 0 until groups.length) {
                val group = groups[groupIndex]
                for (track in 0 until group.length) {
                    val address = Address(renderer, groupIndex, group, track, group.getFormat(track),
                        RendererCapabilities.getFormatSupport(supports[renderer][groupIndex][track]) == C.FORMAT_HANDLED)
                    if (type == C.TRACK_TYPE_AUDIO) audio += address else text += address
                }
            }
        }
        fun selected(address: Address) = definitions[address.renderer]?.let {
            it.group == address.group && address.track in it.tracks
        } == true
        fun manual(addresses: List<Address>): String? = addresses.firstOrNull { address ->
            params.overrides[address.group]?.trackIndices?.contains(address.track) == true
        }?.id
        // Group identities can change during a metadata refresh without a new prepare call.
        // Read semantic intent from the retained explicit overrides before remapping them.
        val preference = captureTrackIntent(params, transferred, null)
        val mode = when {
            preference?.subtitleMode == "auto" -> SubtitleMode.AUTO
            preference?.subtitleMode == "on" -> SubtitleMode.ON
            preference?.subtitleMode == "off" -> SubtitleMode.OFF
            preference?.subtitlesDisabled == true -> SubtitleMode.OFF
            preference?.subtitleLanguage != null -> SubtitleMode.ON
            configuration.subtitleMode == "on" -> SubtitleMode.ON
            configuration.subtitleMode == "off" -> SubtitleMode.OFF
            else -> SubtitleMode.AUTO
        }
        val decision = selectPlaybackTracks(TrackSelectionInput(
            preferredLanguage = configuration.language,
            preferredRegion = configuration.region,
            preferredSubtitleLanguage = null,
            subtitleMode = mode,
            audio = audio.map { a -> SelectionAudioTrack(a.id, a.format.language,
                a.format.channelCount.takeIf { it > 0 }?.toUInt(),
                a.format.selectionFlags and C.SELECTION_FLAG_DEFAULT != 0,
                a.playable, audioRole(a.format), outputFit?.invoke(a.format) ?:
                    if (info.getRendererName(a.renderer) == "FfmpegAudioRenderer") output.pcmFit(a.format) else output.fit(a.format)) },
            subtitles = text.map { a -> SelectionSubtitleTrack(a.id, a.format.language,
                a.format.selectionFlags and C.SELECTION_FLAG_DEFAULT != 0,
                a.format.selectionFlags and C.SELECTION_FLAG_FORCED != 0,
                a.format.roleFlags and C.ROLE_FLAG_DESCRIBES_MUSIC_AND_SOUND != 0, a.playable) },
            currentAudioId = audio.firstOrNull(::selected)?.id,
            currentSubtitleId = text.firstOrNull(::selected)?.id,
            manualAudioId = manual(audio), manualSubtitleId = manual(text),
            manualAudioLanguage = preference?.audioLanguage, manualSubtitleLanguage = preference?.subtitleLanguage,
            manualSubtitlesOff = C.TRACK_TYPE_TEXT in params.disabledTrackTypes ||
                (manual(text) == null && (preference?.subtitleMode == "off" || preference?.subtitlesDisabled == true)),
        ))
        fun apply(type: Int, id: String?, addresses: List<Address>) {
            for (renderer in 0 until info.rendererCount) if (info.getRendererType(renderer) == type) definitions[renderer] = null
            addresses.firstOrNull { it.id == id }?.let { definitions[it.renderer] = ExoTrackSelection.Definition(it.group, it.track) }
        }
        if (decision.audioId != null) apply(C.TRACK_TYPE_AUDIO, decision.audioId, audio)
        apply(C.TRACK_TYPE_TEXT, decision.subtitleId, text)
        PlaybackDiagnosticLog.debug("TrackSelection", "audio=${decision.audioId} subtitle=${decision.subtitleId} mode=$mode reason=${decision.audioReason}/${decision.subtitleReason}")
        return definitions
    }
}

internal fun audioRole(format: Format): AudioTrackRole {
    val reported = when {
        format.roleFlags and C.ROLE_FLAG_COMMENTARY != 0 -> AudioTrackRole.COMMENTARY
        format.roleFlags and C.ROLE_FLAG_DESCRIBES_VIDEO != 0 -> AudioTrackRole.DESCRIPTION
        format.roleFlags and C.ROLE_FLAG_MAIN != 0 -> AudioTrackRole.MAIN
        else -> AudioTrackRole.UNKNOWN
    }
    return resolvePlaybackAudioRole(reported, format.label)
}

@androidx.annotation.RequiresApi(32)
private class SpatializerChanges(manager: AudioManager, changed: () -> Unit) {
    private val spatializer = manager.spatializer
    private val listener = object : Spatializer.OnSpatializerStateChangedListener {
        override fun onSpatializerEnabledChanged(spatializer: Spatializer, enabled: Boolean) = changed()
        override fun onSpatializerAvailableChanged(spatializer: Spatializer, available: Boolean) = changed()
    }
    init {
        val handler = Handler(Looper.getMainLooper())
        spatializer.addOnSpatializerStateChangedListener({ handler.post(it) }, listener)
    }
    fun close() = spatializer.removeOnSpatializerStateChangedListener(listener)
}
