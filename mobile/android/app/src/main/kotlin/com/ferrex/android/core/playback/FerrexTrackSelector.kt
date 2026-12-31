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
import com.ferrex.connectivity.FilmStart
import com.ferrex.presentation.core.*
import com.ferrex.presentation.ffi.resolvePlaybackAudioRole
import com.ferrex.presentation.ffi.sourceAudioRole
import com.ferrex.presentation.ffi.selectPlaybackTracks
import com.ferrex.presentation.ffi.selectDialogue

/** Runs before renderers start. Native explicit overrides are applied by Media3 after this policy. */
internal class FerrexTrackSelector(context: Context,
    /** Speakers came or went. */
    private val outputChanged: () -> Unit = {},
    private val outputFit: ((Format) -> AudioOutputFit)? = null,
) : DefaultTrackSelector(context, FilmQualities) {
    private val app = context.applicationContext
    private val output = AndroidAudioOutput(app)
    @Volatile private var defaults: PlaybackDefaults? = null
    @Volatile private var transferred: PlaybackTrackPreferences? = null
    @Volatile private var film: FilmStart? = null
    @Volatile private var dialogue: String? = null
    private val manager = context.getSystemService(AudioManager::class.java)
    private val routeChanges = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>) { outputChanged(); invalidate() }
        override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) { outputChanged(); invalidate() }
    }
    // Media3's own spatializer invalidation intentionally excludes TVs. Our policy does not.
    private val spatializerChanges = if (Build.VERSION.SDK_INT >= 32) SpatializerChanges(manager, ::invalidate) else null
    init { manager.registerAudioDeviceCallback(routeChanges, Handler(Looper.getMainLooper())) }

    fun prepare(defaults: PlaybackDefaults?, preferences: PlaybackTrackPreferences?, film: FilmStart? = null,
        dialogue: String? = null) {
        this.dialogue = dialogue
        this.defaults = defaults
        transferred = preferences
        this.film = film
        invalidate()
    }

    override fun release() {
        manager.unregisterAudioDeviceCallback(routeChanges)
        if (Build.VERSION.SDK_INT >= 32) spatializerChanges?.close()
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
        val known = film?.soundtracksFor(audio.map { it.format }).orEmpty()
        val hasSourceDefault = audio.any { it.playable && known[it.format]?.isDefault == true }
        fun Address.role(): AudioTrackRole {
            val native = audioRole(format)
            val source = known[format] ?: return native
            return sourceAudioRole(native, source.title, source.commentary, source.visualImpaired, source.matchesDefault)
        }
        fun Address.language() = format.language ?: known[format]?.language
        fun Address.isDefault() = if (hasSourceDefault && group.type == C.TRACK_TYPE_AUDIO)
            known[format]?.isDefault == true else format.selectionFlags and C.SELECTION_FLAG_DEFAULT != 0
        fun manual(addresses: List<Address>): String? = addresses.firstOrNull { address ->
            params.overrides[address.group]?.trackIndices?.contains(address.track) == true
        }?.id
        fun added(key: String?) = key?.let { text.firstOrNull { addedSubtitle(it.format.id)?.key == key } }
        // The server chose by these same rules when it made what plays. Until the viewer changes the sound, its
        // choice stands, and nothing else that it would have to draw takes part.
        val drawn = added(film?.drawn?.key())
        // Media3 forgets a choice when another form of the film groups its tracks differently.
        fun before(type: Int): Format? = params.overrides.values.firstNotNullOfOrNull { one ->
            one.trackIndices.firstOrNull()?.takeIf { one.type == type }?.let(one.mediaTrackGroup::getFormat)
        }
        fun List<Address>.closestTo(before: Format, purpose: (Format) -> Any) =
            filter { it.playable && it.format.language == before.language && purpose(it.format) == purpose(before) }
                .maxWithOrNull(compareBy<Address>({ it.format.label == before.label }, { it.format.channelCount == before.channelCount }))
        val chosenAudio = manual(audio) ?: audio.firstOrNull { it.playable && known[it.format]?.chosen == true }?.id
            ?: before(C.TRACK_TYPE_AUDIO)?.let { audio.closestTo(it, ::audioRole) }?.id
        val chosenText = manual(text) ?: before(C.TRACK_TYPE_TEXT)?.let { chosen ->
            // In another file of the same title their number can belong to others.
            added(addedSubtitle(chosen.id)?.key)?.takeIf { it.format.isLabeledLike(chosen) } ?: drawn ?: text.closestTo(chosen) {
                (it.selectionFlags and C.SELECTION_FLAG_FORCED) to (it.roleFlags and C.ROLE_FLAG_DESCRIBES_MUSIC_AND_SOUND)
            }
        }?.id
        val settled = params.overrides.values.none { it.type == C.TRACK_TYPE_AUDIO }
        fun needsDrawing(one: Address) = addedSubtitle(one.format.id)?.drawn == true
        fun alike(one: Address, other: Address) = one.format.language == other.format.language &&
            (one.format.selectionFlags xor other.format.selectionFlags) and C.SELECTION_FLAG_FORCED == 0
        val candidates = text.filter { one ->
            one.id == chosenText || one == drawn || when {
                settled -> !needsDrawing(one)
                // Of several alike, the one in the picture already, or else one that Media3 shows by itself.
                drawn != null && alike(one, drawn) -> false
                else -> !needsDrawing(one) || text.none { it.playable && !needsDrawing(it) && alike(it, one) }
            }
        }
        // Group identities can change during a metadata refresh without a new prepare call.
        // Read semantic intent from the retained explicit overrides before remapping them.
        val preference = captureTrackIntent(params, transferred, null)
        // Resolve the stored language pair against this file. Overrides and
        // transferred track choices belong to the current playback instead.
        fun Address.trackChoice() = DialogueTrack(id, language(), format.label, isDefault(),
            format.selectionFlags and C.SELECTION_FLAG_FORCED != 0)
        val preferred = dialogue?.takeIf {
            chosenAudio == null && chosenText == null && film?.drawn == null &&
                preference?.audioLanguage == null && preference?.subtitleLanguage == null &&
                preference?.subtitleMode == null && preference?.subtitlesDisabled != true
        }?.let { code ->
            selectDialogue(code,
                audio.filter { it.playable && it.role() !in listOf(AudioTrackRole.COMMENTARY, AudioTrackRole.DESCRIPTION) }.map { it.trackChoice() },
                candidates.filter { it.playable && it.format.roleFlags and C.ROLE_FLAG_COMMENTARY == 0 }.map { it.trackChoice() })
        }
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
            audio = audio.map { a -> SelectionAudioTrack(a.id, a.language(),
                a.format.channelCount.takeIf { it > 0 }?.toUInt() ?: known[a.format]?.channels?.toUInt(),
                a.isDefault(), a.playable, a.role(), outputFit?.invoke(a.format) ?:
                    if (info.getRendererName(a.renderer) == "FfmpegAudioRenderer") output.pcmFit(a.format) else output.fit(a.format)) },
            subtitles = candidates.map { a -> SelectionSubtitleTrack(a.id, a.format.language,
                a.format.selectionFlags and C.SELECTION_FLAG_DEFAULT != 0,
                a.format.selectionFlags and C.SELECTION_FLAG_FORCED != 0,
                a.format.roleFlags and C.ROLE_FLAG_DESCRIBES_MUSIC_AND_SOUND != 0, a.playable) },
            currentAudioId = audio.firstOrNull(::selected)?.id,
            currentSubtitleId = text.firstOrNull(::selected)?.id,
            manualAudioId = chosenAudio,
            manualSubtitleId = chosenText ?: drawn?.id?.takeIf { settled } ?: preferred?.subtitle,
            manualAudioLanguage = preference?.audioLanguage ?: audio.firstOrNull { it.id == preferred?.audio }?.language(),
            manualSubtitleLanguage = preference?.subtitleLanguage,
            preferAudioDescription = params.preferredAudioRoleFlags and C.ROLE_FLAG_DESCRIBES_VIDEO != 0 ||
                app.prefersAudioDescription(),
            manualSubtitlesOff = (preferred != null && preferred.subtitle == null) ||
                C.TRACK_TYPE_TEXT in params.disabledTrackTypes ||
                (chosenText == null && (preference?.subtitleMode == "off" || preference?.subtitlesDisabled == true)),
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

private fun Format.isLabeledLike(other: Format) = language == other.language && label == other.label &&
    selectionFlags == other.selectionFlags && roleFlags == other.roleFlags

internal fun Context.prefersAudioDescription(): Boolean = Build.VERSION.SDK_INT >= 33 &&
    getSystemService(android.view.accessibility.AccessibilityManager::class.java)?.isAudioDescriptionRequested == true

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
