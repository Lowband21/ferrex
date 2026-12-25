@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.media.AudioDeviceInfo
import android.os.Looper
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.exoplayer.BaseRenderer
import androidx.media3.exoplayer.Renderer
import androidx.media3.exoplayer.RendererCapabilities
import androidx.media3.exoplayer.RendererConfiguration
import androidx.media3.exoplayer.source.EmptySampleStream
import androidx.media3.exoplayer.source.MediaSource
import androidx.media3.exoplayer.text.TextOutput
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class FerrexRenderersFactoryTest {
    private class Platform : BaseRenderer(C.TRACK_TYPE_AUDIO) {
        var released = false
        override fun getName() = "platform"
        override fun render(positionUs: Long, elapsedRealtimeUs: Long) {}
        override fun isReady() = true
        override fun isEnded() = false
        override fun supportsFormat(format: Format) = RendererCapabilities.create(C.FORMAT_HANDLED)
        override fun onRelease() { released = true }
        fun capabilitiesChanged() = onRendererCapabilitiesChanged()
    }

    @Test fun gatedPlatformRendererKeepsMedia3LifecycleAndCapabilityListener() {
        val platform = Platform()
        var softwareMime: String? = null
        val gated = softwareGated(platform) { it == softwareMime }
        val changed = mutableListOf<Renderer>()
        gated.capabilities.setListener { changed += it }
        platform.capabilitiesChanged()
        assertEquals(listOf<Renderer>(platform), changed)
        gated.capabilities.clearListener()
        platform.capabilitiesChanged()
        assertEquals(1, changed.size)

        val ac3 = Format.Builder().setSampleMimeType(MimeTypes.AUDIO_AC3).build()
        assertEquals(C.FORMAT_HANDLED, RendererCapabilities.getFormatSupport(gated.capabilities.supportsFormat(ac3)))
        softwareMime = MimeTypes.AUDIO_AC3
        assertEquals(C.FORMAT_UNSUPPORTED_TYPE, RendererCapabilities.getFormatSupport(gated.capabilities.supportsFormat(ac3)))

        // ExoPlayer releases renderers through this call; it must reach the audio sink's owner.
        gated.release()
        assertTrue(platform.released)
    }

    @Test fun whatTheSpeakersRefuseTheNextFilmKnowsUntilOthersAreConnected() {
        val receiver = setOf(Speaker(AudioDeviceInfo.TYPE_HDMI, "receiver"))
        RefusedSound.connected(receiver)
        RefusedSound.add(MimeTypes.AUDIO_DTS, receiver)
        // Android names the speakers that are there to every new player, and each film has its own.
        RefusedSound.connected(receiver)
        assertTrue(RefusedSound.holds(MimeTypes.AUDIO_DTS))
        assertFalse(RefusedSound.holds(MimeTypes.AUDIO_AC3))
        RefusedSound.connected(receiver + Speaker(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, "headphones"))
        assertFalse(RefusedSound.holds(MimeTypes.AUDIO_DTS))
    }

    @Test @Config(sdk = [28]) fun speakersOnUsbDoNotGetWhatOnlyHdmiTakes() {
        val tv = setOf(Speaker(AudioDeviceInfo.TYPE_HDMI, "TV"))
        RefusedSound.connected(tv + Speaker(AudioDeviceInfo.TYPE_USB_HEADSET, "speakers"))
        assertTrue(RefusedSound.holds(MimeTypes.AUDIO_DTS))
        assertTrue(RefusedSound.holds(MimeTypes.AUDIO_TRUEHD))
        assertFalse(RefusedSound.holds(MimeTypes.AUDIO_E_AC3))
        RefusedSound.connected(tv)
        assertFalse(RefusedSound.holds(MimeTypes.AUDIO_DTS))
    }

    @Test fun theDolbyVisionOfADiscPlaysAsTheHdrPictureInsideIt() {
        fun dolbyVision(codecs: String) = Format.Builder().setSampleMimeType(MimeTypes.VIDEO_DOLBY_VISION).setCodecs(codecs)
            .setWidth(3840).setHeight(2160).build()
        val disc = dolbyVision("dvhe.07.06")
        assertEquals(MimeTypes.VIDEO_H265, disc.withoutSecondLayer { false }.sampleMimeType)
        assertEquals("hvc1.2.4.L30.B0", disc.withoutSecondLayer { false }.codecs)
        assertSame(disc, disc.withoutSecondLayer { true })
        // Media3 falls back by itself for the first of these. The colours of the second only Dolby Vision knows.
        for (codecs in listOf("dvhe.08.06", "dvhe.05.06")) dolbyVision(codecs).let { assertSame(it, it.withoutSecondLayer { false }) }
    }

    @Test fun pgsSubtitlesStayRawUntilTheSelectedTrackIsDecoded() {
        val pgs = Format.Builder().setSampleMimeType(MimeTypes.APPLICATION_PGS).build()
        val srt = Format.Builder().setSampleMimeType(MimeTypes.APPLICATION_SUBRIP).build()
        val dvb = Format.Builder().setSampleMimeType(MimeTypes.APPLICATION_DVBSUBS).build()
        assertFalse(ExtractionSubtitleParsers.supportsFormat(pgs))
        // Text keeps extraction-time parsing, the only path that merges overlapping cues, and DVB
        // keeps it because legacy decoding would reset its page state on every seek.
        assertTrue(ExtractionSubtitleParsers.supportsFormat(srt))
        assertTrue(ExtractionSubtitleParsers.supportsFormat(dvb))

        // Media3 reports raw PGS as handled either way; without legacy decoding, enabling the
        // selected track throws IllegalStateException on the playback thread.
        val renderer = subtitleRenderer(TextOutput { }, Looper.getMainLooper())
        assertEquals(C.FORMAT_HANDLED, RendererCapabilities.getFormatSupport(renderer.capabilities.supportsFormat(pgs)))
        renderer.enable(RendererConfiguration.DEFAULT, arrayOf(pgs), EmptySampleStream(), 0, false, false, 0, 0,
            MediaSource.MediaPeriodId(Any()))
        renderer.disable()
        renderer.release()
    }
}
