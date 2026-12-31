@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.media.AudioFormat
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.Timeline
import androidx.media3.common.TrackGroup
import androidx.media3.common.TrackSelectionOverride
import androidx.media3.common.Tracks
import androidx.media3.exoplayer.RendererCapabilities
import androidx.media3.exoplayer.source.MediaSource
import androidx.media3.exoplayer.source.TrackGroupArray
import com.ferrex.connectivity.FilmSoundtrack
import com.ferrex.connectivity.FilmStart
import com.ferrex.connectivity.FilmSubtitleChoice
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
    /** As Media3 numbers the tracks of merged sources, and one that only the server can draw. */
    private fun drawn(source: Int, track: Int, language: String) = subtitle("$source:ferrex-drawn:track:$track", language)
    private fun start(drawn: Int? = null) = FilmStart("media3", "?stream", null, emptyList(), emptyList(), drawn?.let { FilmSubtitleChoice.Track(it.toUInt()) })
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
    @Test fun theSoundtrackThatPlaysIsTheOneWithItsPlaceInTheFile() {
        val named = { track: Int, name: String? -> FilmSoundtrack(track.toUInt(), name, false, "sound $track") }
        fun playing(film: FilmStart, vararg groups: TrackGroup, at: Int) = film.soundtrackOf(Tracks(groups.mapIndexed { index, group ->
            Tracks.Group(group, false, intArrayOf(C.FORMAT_HANDLED), booleanArrayOf(index == at)) }))
        val original = FilmStart("media3", null, null, listOf(named(1, null), named(2, null), named(5, null)), emptyList(), null)
        // The second one has another decoder, and Media3 lists it last.
        val tracks = arrayOf(audio("0:2", "en", 6), audio("0:11", "de", 2), audio("0:3", "en", 2))
        assertEquals(1u, playing(original, *tracks, at = 0))
        assertEquals(5u, playing(original, *tracks, at = 1))
        assertEquals(2u, playing(original, *tracks, at = 2))
        assertNull("Not the soundtracks that the server knows", playing(original, tracks[0], tracks[1], at = 0))

        val stream = original.copy(stream = "?stream", soundtracks = listOf(named(1, "English"), named(2, "English 2")))
        assertEquals(2u, playing(stream, audio("a:English", "en", 2, "English"), audio("a:English 2", "en", 2, "English 2"), at = 1))
        val duplicate = stream.copy(soundtracks = listOf(named(1, "English"), named(2, "English")))
        assertNull(playing(duplicate, audio("a:English", "en", 2, "English"), at = 0))
        assertNull(playing(original, tracks[0], tracks[1], audio("1:2", "en", 2), at = 0))
    }
    @Test fun seriesLanguagesFollowTheEpisodeUnlessTheViewerChoseTracksByHand() {
        val selector = selector()
        try {
            val defaults = PlaybackDefaults("en", null, "auto")
            val en = audio("dub", "en", 2)
            val ja = audio("original", "ja", 2)
            val signs = TrackGroup("signs", Format.Builder().setId("signs").setSampleMimeType("application/x-subrip")
                .setLanguage("en").setLabel("Signs & Songs").build())
            val full = subtitle("all", "en")
            selector.prepare(defaults, null, dialogue = "ja/en")
            assertEquals("original" to "all", select(selector, en, ja, signs, full))
            selector.prepare(defaults, null, dialogue = "en/en")
            assertEquals("dub" to "signs", select(selector, ja, en, full, signs))
            assertEquals("original" to "all", select(selector, ja, full, signs))
            selector.prepare(defaults, PlaybackTrackPreferences("ja", null, true, "off"), dialogue = "en/en")
            assertEquals("original" to null, select(selector, en, ja, signs, full))
        } finally { selector.release() }
    }

    @Test fun languagePrecedesSurroundAndStereoFitsTheRouteBeforeOutput() {
        val selector = selector()
        try {
            selector.prepare(PlaybackDefaults("en-US", "US", "auto"), null)
            assertEquals("english-stereo" to null, select(selector, audio("foreign", "ja", 8),
                audio("english-surround", "eng", 6, roles = C.ROLE_FLAG_MAIN),
                audio("english-stereo", "en", 2, roles = C.ROLE_FLAG_MAIN), subtitle("english-sub", "en")))
        } finally { selector.release() }
    }

    @Test fun onlyVerifiedStereoMayReplaceTheDefaultEvenWhenRenderersReorderTracks() {
        val selector = selector()
        try {
            val defaults = PlaybackDefaults("en", null, "auto")
            val main = FilmSoundtrack(1u, null, false, isDefault = true)
            val stereo = FilmSoundtrack(2u, null, false)
            val description = FilmSoundtrack(3u, null, false, visualImpaired = true)
            val tracks = arrayOf(audio("0:4", "en", 2), audio("0:2", "en", 6), audio("0:3", "en", 2))
            fun prepare(mix: FilmSoundtrack) = selector.prepare(defaults, null,
                FilmStart("media3", null, null, listOf(main, mix, description), emptyList(), null))
            prepare(stereo)
            assertEquals("0:2" to null, select(selector, *tracks))
            prepare(stereo.copy(matchesDefault = true))
            assertEquals("0:3" to null, select(selector, *tracks))
            selector.parameters = selector.buildUponParameters().setPreferredAudioRoleFlags(C.ROLE_FLAG_DESCRIBES_VIDEO).build()
            assertEquals("0:4" to null, select(selector, *tracks))
            selector.parameters = selector.buildUponParameters().setOverrideForType(TrackSelectionOverride(tracks[1], 0)).build()
            assertEquals("0:2" to null, select(selector, *tracks))
        } finally { selector.release() }
    }

    @Test fun aTitleOnlyDescriptionCannotMasqueradeAsADub() {
        val selector = selector()
        try {
            selector.prepare(PlaybackDefaults("en", null, "auto"), null)
            assertEquals("program" to "full", select(selector, audio("description", "en", 2, "English Audio Description"),
                audio("program", "ja", 6), subtitle("full", "en")))
        } finally { selector.release() }
    }

    @Test fun aPlaylistDefaultCannotReplaceTheSourceWithAnUnverifiedMix() {
        val selector = selector()
        try {
            val main = FilmSoundtrack(1u, "English", false, isDefault = true)
            val other = FilmSoundtrack(2u, "English 2", false)
            val playlist = start().copy(soundtracks = listOf(main, other))
            selector.prepare(PlaybackDefaults("en", null, "auto"), null, playlist)
            val stereo = audio("stereo", "en", 2, "English 2").getFormat(0).buildUpon()
                .setSelectionFlags(C.SELECTION_FLAG_DEFAULT).build()
            val surround = audio("surround", "en", 6, "English")
            assertEquals("surround" to null, select(selector, TrackGroup("stereo", stereo), surround))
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
    @Test fun subtitlesInThePictureStayWithoutAnotherRequest() {
        val selector = selector()
        try {
            val audio = audio("ja", "ja", 2)
            selector.prepare(PlaybackDefaults("en", null, "auto"), null, start(drawn = 4))
            assertEquals("ja" to "2:ferrex-drawn:track:4", select(selector, audio, subtitle("0:text", "en"), drawn(1, 3, "en"), drawn(2, 4, "en")))
            // Its own rules never lead to a track that takes one: the server has weighed those already.
            selector.prepare(PlaybackDefaults("en", null, "auto"), null, start())
            assertEquals("ja" to null, select(selector, audio, drawn(1, 3, "en")))
            assertEquals("ja" to "0:text", select(selector, audio, subtitle("0:text", "en"), drawn(1, 3, "en")))
        } finally { selector.release() }
    }

    @Test fun anotherSoundtrackCanCallForSubtitlesThatTheServerDraws() {
        val selector = selector()
        try {
            val japanese = audio("ja", "ja", 2)
            val unnamed = audio("unnamed", null, 2)
            selector.prepare(PlaybackDefaults("en", null, "auto"), null, start())
            assertEquals("unnamed" to null, select(selector, unnamed, japanese, drawn(1, 3, "en")))
            selector.parameters = selector.buildUponParameters().setOverrideForType(TrackSelectionOverride(japanese, 0)).build()
            assertEquals("ja" to "1:ferrex-drawn:track:3", select(selector, unnamed, japanese, drawn(1, 3, "en")))
            assertEquals("ja" to "0:text", select(selector, unnamed, japanese, drawn(1, 3, "en"), subtitle("0:text", "en")))
            // Of two alike, the one in the picture.
            selector.prepare(PlaybackDefaults("en", null, "auto"), null, start(drawn = 4))
            assertEquals("ja" to "2:ferrex-drawn:track:4", select(selector, unnamed, japanese, drawn(1, 3, "en"), drawn(2, 4, "en")))
            selector.parameters = selector.buildUponParameters().setOverrideForType(TrackSelectionOverride(unnamed, 0)).build()
            assertEquals("unnamed" to null, select(selector, unnamed, japanese, drawn(2, 4, "en")))
        } finally { selector.release() }
    }

    @Test fun aChosenSubtitleIsFoundAgainInAnotherFormOfTheFilm() {
        val selector = selector()
        try {
            val audio = audio("en", "en", 2)
            selector.prepare(PlaybackDefaults("en", null, "auto"), null, start())
            selector.parameters = selector.buildUponParameters()
                .setOverrideForType(TrackSelectionOverride(drawn(1, 3, "de"), 0)).build()
            assertEquals("en" to "2:ferrex-drawn:track:3", select(selector, audio, drawn(1, 5, "de"), drawn(2, 3, "de")))
            // Another file of the title has others under that number.
            assertEquals("en" to "2:ferrex-drawn:track:5", select(selector, audio, drawn(1, 3, "en"), drawn(2, 5, "de")))
            // Off ends even what is in the picture.
            selector.prepare(PlaybackDefaults("en", null, "auto"), null, start(drawn = 3))
            selector.parameters = selector.buildUponParameters().setTrackTypeDisabled(C.TRACK_TYPE_TEXT, true).build()
            assertEquals("en" to null, select(selector, audio, drawn(2, 3, "de")))
        } finally { selector.release() }
    }

    @Test fun aChosenTrackIsFoundAgainWhereItsLanguageHasSeveral() {
        val selector = selector()
        try {
            fun text(id: String, roles: Int = 0) = TrackGroup(id, Format.Builder().setId(id).setSampleMimeType("text/vtt")
                .setLanguage("en").setRoleFlags(roles).build())
            val described = C.ROLE_FLAG_DESCRIBES_MUSIC_AND_SOUND
            selector.prepare(PlaybackDefaults("en", null, "auto"), null, start())
            selector.parameters = selector.buildUponParameters()
                .setOverrideForType(TrackSelectionOverride(audio("2", "en", 2, label = "Director's Commentary"), 0))
                .setOverrideForType(TrackSelectionOverride(text("5", described), 0)).build()
            assertEquals("commentary" to "described", select(selector, audio("film", "en", 2),
                audio("cast", "en", 2, label = "Cast Commentary"), audio("commentary", "en", 2, label = "Director's Commentary"),
                text("plain"), text("described", described)))
            // Without a title, by its channels.
            selector.parameters = selector.buildUponParameters().clearOverridesOfType(C.TRACK_TYPE_TEXT)
                .setOverrideForType(TrackSelectionOverride(audio("1", "en", 6), 0)).build()
            assertEquals("surround" to null, select(selector, audio("stereo", "en", 2), audio("surround", "en", 6)))
        } finally { selector.release() }
    }

    @Test fun theNoneOfThePhoneMenuTurnsAutomaticSubtitlesOff() {
        val selector = selector()
        try {
            val text = subtitle("english", "en")
            selector.prepare(PlaybackDefaults("en", null, "auto"), null)
            assertEquals("ja" to "english", select(selector, audio("ja", "ja", 2), text))
            // What Media3's own menu does for its "None" entry.
            selector.parameters = selector.buildUponParameters().clearOverridesOfType(C.TRACK_TYPE_TEXT)
                .setIgnoredTextSelectionFlags(C.SELECTION_FLAG_FORCED.inv()).setPreferredTextLanguage(null).build()
            assertEquals("ja" to null, select(selector, audio("ja", "ja", 2), text))
            assertEquals("off", captureTrackIntent(selector.parameters, null, PlaybackDefaults("en", null, "auto")).subtitleMode)
            selector.parameters = selector.buildUponParameters().setOverrideForType(TrackSelectionOverride(text, 0)).build()
            assertEquals("ja" to "english", select(selector, audio("ja", "ja", 2), text))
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
