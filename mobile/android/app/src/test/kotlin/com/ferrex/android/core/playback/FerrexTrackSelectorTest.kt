@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.media.AudioFormat
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.Timeline
import androidx.media3.common.TrackGroup
import androidx.media3.common.TrackSelectionOverride
import androidx.media3.exoplayer.RendererCapabilities
import androidx.media3.exoplayer.source.MediaSource
import androidx.media3.exoplayer.source.TrackGroupArray
import com.ferrex.presentation.core.AudioOutputFit
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

/** Exercise Media3's actual mapping/override pipeline with the shared Rust policy. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28])
class FerrexTrackSelectorTest {
    private fun audio(id: String, language: String?, channels: Int, label: String? = null, roles: Int = 0) = TrackGroup(id,
        Format.Builder().setId(id).setSampleMimeType("audio/ac3").setLanguage(language).setChannelCount(channels)
            .setSampleRate(48_000).setLabel(label).setRoleFlags(roles).build())
    private fun subtitle(id: String, language: String) = TrackGroup(id,
        Format.Builder().setId(id).setSampleMimeType("application/x-subrip").setLanguage(language).build())
    private fun capabilities(type: Int) = object : RendererCapabilities {
        override fun getName() = "test-$type"
        override fun getTrackType() = type
        override fun supportsFormat(format: Format) = RendererCapabilities.create(
            if ((format.sampleMimeType?.startsWith("audio/") == true) == (type == C.TRACK_TYPE_AUDIO)) C.FORMAT_HANDLED else C.FORMAT_UNSUPPORTED_TYPE)
        override fun supportsMixedMimeTypeAdaptation() = RendererCapabilities.ADAPTIVE_NOT_SUPPORTED
    }
    private fun select(selector: FerrexTrackSelector, vararg groups: TrackGroup): Pair<String?, String?> {
        val result = selector.selectTracks(arrayOf(capabilities(C.TRACK_TYPE_AUDIO), capabilities(C.TRACK_TYPE_TEXT)),
            TrackGroupArray(*groups), MediaSource.MediaPeriodId("period"), Timeline.EMPTY)
        return result.selections[0]?.selectedFormat?.id to result.selections[1]?.selectedFormat?.id
    }
    private fun selector() = FerrexTrackSelector(RuntimeEnvironment.getApplication()) { format ->
        if (format.channelCount <= 2) AudioOutputFit.NATIVE else AudioOutputFit.DOWNMIX
    }.also { it.init({}, androidx.media3.exoplayer.upstream.DefaultBandwidthMeter.Builder(RuntimeEnvironment.getApplication()).build()) }

    @Test fun encodedSurroundCapabilitiesDoNotBecomePcmCapabilities() {
        val encoded = AudioOutputProfile(AudioFormat.ENCODING_AC3, listOf(AudioFormat.CHANNEL_OUT_5POINT1))
        val stereo = AudioOutputProfile(AudioFormat.ENCODING_PCM_16BIT, listOf(AudioFormat.CHANNEL_OUT_STEREO))
        assertEquals(2, pcmChannelCapacity(listOf(encoded, stereo)))
        assertNull(pcmChannelCapacity(listOf(encoded)))
        assertEquals(6, pcmChannelCapacity(listOf(AudioOutputProfile(AudioFormat.ENCODING_PCM_FLOAT, emptyList(), listOf(0b111111)))))
        assertNull(pcmChannelCapacity(listOf(AudioOutputProfile(AudioFormat.ENCODING_PCM_16BIT, listOf(AudioFormat.CHANNEL_OUT_DEFAULT)))))
    }
    @Test fun refreshRetainsOnlyExplicitIntentAndDoesNotFreezeAccountMode() {
        val defaults = PlaybackDefaults("en", "US", "auto")
        val inherited = androidx.media3.common.TrackSelectionParameters.DEFAULT_WITHOUT_CONTEXT
        assertEquals("auto", captureTrackIntent(inherited, null, defaults).subtitleMode)
        assertNull(captureTrackIntent(inherited, null, null).subtitleMode)
        val manual = inherited.buildUpon().setOverrideForType(TrackSelectionOverride(audio("ja", "ja", 2), 0))
            .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, true).build()
        assertEquals(PlaybackTrackPreferences("ja", null, true, "off"), captureTrackIntent(manual, null, null))
    }
    @Test fun languagePrecedesSurroundAndStereoFitsTheRouteBeforeOutput() {
        val selector = selector()
        try {
            selector.prepare(PlaybackDefaults("en-US", "US", "auto"), null)
            assertEquals("english-stereo" to null, select(selector, audio("foreign", "ja", 8),
                audio("english-surround", "eng", 6), audio("english-stereo", "en", 2), subtitle("english-sub", "en")))
        } finally { selector.release() }
    }

    @Test fun titleOnlyCommentaryCannotBeatProgramAudioThatNeedsDownmixing() {
        val selector = selector()
        try {
            selector.prepare(PlaybackDefaults("en", null, "auto"), null)
            assertEquals("program" to null, select(selector,
                audio("commentary", "en", 2, label = "Director's Commentary"),
                audio("program", "en", 6)))
        } finally { selector.release() }
    }

    @Test fun flaggedCommentaryCannotReplaceForeignProgramAudio() {
        val selector = selector()
        try {
            selector.prepare(PlaybackDefaults("en", null, "auto"), null)
            assertEquals("program" to "english-sub", select(selector,
                audio("commentary", "en", 2, roles = C.ROLE_FLAG_COMMENTARY),
                audio("program", "ja", 6), subtitle("english-sub", "en")))
        } finally { selector.release() }
    }

    @Test fun explicitNativeCommentarySelectionRemainsAvailable() {
        val selector = selector()
        try {
            val commentary = audio("commentary", "en", 2, label = "Cast commentary")
            selector.prepare(PlaybackDefaults("en", null, "auto"), null)
            selector.parameters = selector.buildUponParameters()
                .setOverrideForType(TrackSelectionOverride(commentary, 0)).build()
            assertEquals("commentary" to null, select(selector, commentary, audio("program", "en", 6)))
        } finally { selector.release() }
    }

    @Test fun audioDescriptionIsPreferredToCommentaryWhenProgramAudioIsAbsent() {
        val selector = selector()
        try {
            selector.prepare(PlaybackDefaults("en", null, "auto"), null)
            assertEquals("description" to "english-sub", select(selector,
                audio("commentary", "en", 2, roles = C.ROLE_FLAG_COMMENTARY),
                audio("description", "ja", 6, label = "Descriptive commentary", roles = C.ROLE_FLAG_DESCRIBES_VIDEO),
                subtitle("english-sub", "en")))
        } finally { selector.release() }
    }

    @Test fun regionRefinesInheritedSubtitleLanguage() {
        val selector = selector()
        try {
            selector.prepare(PlaybackDefaults("pt", "BR", "on"), null)
            assertEquals("pt-audio" to "brazilian", select(selector, audio("pt-audio", "pt", 2),
                subtitle("portuguese", "pt-PT"), subtitle("brazilian", "pt-BR")))
        } finally { selector.release() }
    }
    @Test fun autoForeignAudioEnablesMatchingSubtitlesButUnknownAudioDoesNot() {
        val selector = selector()
        try {
            selector.prepare(PlaybackDefaults("en", null, "auto"), null)
            assertEquals("japanese" to "english", select(selector, audio("japanese", "ja", 2), subtitle("english", "eng"), subtitle("french", "fr")))
            assertEquals("unknown" to null, select(selector, audio("unknown", null, 2), subtitle("english", "en")))
        } finally { selector.release() }
    }

    @Test fun explicitNativeSelectionsAndOffSurvivePolicyReevaluation() {
        val selector = selector()
        try {
            val japanese = audio("japanese", "ja", 2)
            selector.prepare(PlaybackDefaults("en", null, "on"), null)
            selector.parameters = selector.buildUponParameters()
                .setOverrideForType(TrackSelectionOverride(japanese, 0)).setTrackTypeDisabled(C.TRACK_TYPE_TEXT, true).build()
            assertEquals("japanese" to null, select(selector, japanese, audio("english", "en", 2), subtitle("english-sub", "en")))
        } finally { selector.release() }
    }

    @Test fun manualLanguagesSurviveNativeGroupReplacementWithoutAnotherPrepare() {
        val selector = selector()
        try {
            val oldAudio = audio("old-ja", "ja", 2)
            val oldText = subtitle("old-fr", "fr")
            selector.prepare(PlaybackDefaults("en", null, "off"), null)
            selector.parameters = selector.buildUponParameters()
                .setOverrideForType(TrackSelectionOverride(oldAudio, 0))
                .setOverrideForType(TrackSelectionOverride(oldText, 0)).build()
            assertEquals("old-ja" to "old-fr", select(selector, oldAudio, oldText))
            assertEquals("new-ja" to "new-fr", select(selector, audio("en", "en", 2), audio("new-ja", "ja", 2),
                subtitle("new-en", "en"), subtitle("new-fr", "fr")))
        } finally { selector.release() }
    }
    @Test fun transferredManualAudioDoesNotChangeAutoMatchingAudioAvailability() {
        val selector = selector()
        try {
            selector.prepare(PlaybackDefaults("en", null, "auto"), PlaybackTrackPreferences("ja", null, false, "auto"))
            assertEquals("ja" to null, select(selector, audio("ja", "ja", 2), audio("en", "en", 2), subtitle("en-sub", "en")))
            assertEquals("ja" to "en-sub", select(selector, audio("ja", "ja", 2), subtitle("en-sub", "en")))
        } finally { selector.release() }
    }
    @Test fun transferredOffWinsOverOldSubtitleLanguageUntilNewManualSelection() {
        val selector = selector()
        try {
            val text = subtitle("en-sub", "en")
            selector.prepare(PlaybackDefaults("en", null, "on"), PlaybackTrackPreferences("ja", "en", true, "off"))
            assertEquals("ja" to null, select(selector, audio("ja", "ja", 2), text))
            selector.parameters = selector.buildUponParameters().setOverrideForType(TrackSelectionOverride(text, 0)).build()
            assertEquals("ja" to "en-sub", select(selector, audio("ja", "ja", 2), text))
        } finally { selector.release() }
    }
    @Test fun explicitTransferredSubtitleLanguageIsIndependentFromAudioLanguage() {
        val selector = selector()
        try {
            selector.prepare(PlaybackDefaults("de", null, "auto"), PlaybackTrackPreferences("ja", "en", false))
            assertEquals("japanese" to "english-sub", select(selector, audio("japanese", "ja", 2),
                subtitle("german-sub", "de"), subtitle("english-sub", "en")))
        } finally { selector.release() }
    }
}
