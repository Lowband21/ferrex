package com.ferrex.android.core.playback

import android.media.MediaCodecInfo.CodecProfileLevel
import android.view.Display.HdrCapabilities
import androidx.media3.common.MimeTypes
import com.ferrex.connectivity.FilmHdr
import com.ferrex.connectivity.FilmVideoSupport
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** What the server is told about a device, from what Android says about it. */
class AndroidFilmDeviceTest {
    private fun decoder(mimeType: String, vararg profiles: Int, software: Boolean = false, takes: (Int, Int, Double) -> Boolean) =
        VideoDecoder(mimeType, software, profiles.toSet(), takes)
    private fun upTo(width: Int, height: Int, rate: Double) = { w: Int, h: Int, r: Double -> w <= width && h <= height && r <= rate }
    private fun List<FilmVideoSupport>.sizes() = map { Triple(it.maxWidth.toInt(), it.maxHeight.toInt(), it.maxFrameRate) }
    private fun facts(video: List<FilmVideoSupport>, hdr: Set<Int> = emptySet(), passthrough: Set<String> = emptySet(), channels: Int = 2) =
        DeviceFacts(video, 1080, 2400, hdr, passthrough, channels, tv = false)

    @Test fun aDecoderIsReportedAtItsLargestSizeAndAgainWhereASmallerOneIsWorthMore() {
        val plain = decoder(MimeTypes.VIDEO_H265, CodecProfileLevel.HEVCProfileMain, takes = upTo(3840, 2160, 60.0)).support(tv = true)
        assertEquals(listOf(Triple(3840, 2160, 60.0)), plain.sizes())
        assertEquals(8, plain.single().bitDepth.toInt())
        // 8K at 30 and 4K at 120 are the same amount of work. 4K at 60 and 8K at 30 are not.
        val large = decoder(MimeTypes.VIDEO_AV1, CodecProfileLevel.AV1ProfileMain10) { width, _, rate ->
            rate <= if (width > 4096) 24.0 else 120.0
        }.support(tv = true)
        assertEquals(listOf(Triple(7680, 4320, 24.0), Triple(4096, 2160, 120.0)), large.sizes())
        assertTrue(large.all { it.bitDepth.toInt() == 10 })
        assertTrue(decoder(MimeTypes.VIDEO_VP8, takes = { _, _, _ -> false }).support(tv = true).isEmpty())
    }

    @Test fun aDecoderThatWasTooSlowIsReportedWithHalfOfThatWork() {
        val decoders = listOf(
            decoder(MimeTypes.VIDEO_H264, takes = upTo(3840, 2160, 60.0)),
            decoder(MimeTypes.VIDEO_H265, CodecProfileLevel.HEVCProfileMain10, takes = upTo(3840, 2160, 60.0)),
            decoder(MimeTypes.VIDEO_DOLBY_VISION, CodecProfileLevel.DolbyVisionProfileDvheSt, takes = upTo(3840, 2160, 60.0)),
            decoder(MimeTypes.VIDEO_AV1, takes = upTo(3840, 2160, 60.0)))
        val limits = DecoderLimits()
        fun sizes(codec: String) = decoders.flatMap { it.support(tv = true, limits.known) }.filter { it.codec == codec }.sizes().distinct()
        val most = Triple(3840, 2160, 60.0)
        assertEquals(listOf(most, most, most), listOf("h264", "hevc", "av1").map { sizes(it).single() })

        assertTrue(limits.lower(DecodedPicture("hevc", 3840, 2160, 24.0)))
        assertEquals("Dolby Vision is HEVC as well", listOf(Triple(2560, 1440, 25.0)), sizes("hevc"))
        assertEquals("No larger than that in H.264, but all of HD", listOf(Triple(2560, 1440, 30.0), Triple(1920, 1080, 60.0)), sizes("h264"))
        assertEquals(listOf(most), sizes("av1"))
        assertFalse("Known already", limits.lower(DecodedPicture("hevc", 3840, 2160, 60.0)))

        assertTrue(limits.lower(DecodedPicture("hevc", 1920, 1080, 24.0)))
        assertEquals(listOf(Triple(1280, 720, 25.0), Triple(720, 576, 60.0)), sizes("hevc"))
        assertEquals("What it plays in time stays", Triple(1920, 1080, 60.0), sizes("h264").last())
    }

    @Test fun aProcessorIsNotTrustedWithEverythingItsDecoderTakes() {
        val decoder = decoder(MimeTypes.VIDEO_AV1, software = true, takes = upTo(7680, 4320, 120.0))
        assertEquals(listOf(Triple(1920, 1080, 30.0)), decoder.support(tv = false).sizes())
        assertEquals(listOf(Triple(1280, 720, 30.0)), decoder.support(tv = true).sizes())
    }

    @Test fun mpeg4SaysWhichOfItsTwoCommonProfilesItPlays() {
        val simple = decoder(MimeTypes.VIDEO_MP4V, CodecProfileLevel.MPEG4ProfileSimple, takes = upTo(1920, 1080, 30.0))
        val advanced = decoder(MimeTypes.VIDEO_MP4V, CodecProfileLevel.MPEG4ProfileAdvancedSimple, takes = upTo(1920, 1080, 30.0))
        assertEquals(listOf("Simple Profile"), simple.support(tv = true).single().profiles)
        assertEquals(listOf("Simple Profile", "Advanced Simple Profile"), advanced.support(tv = true).single().profiles)
    }

    @Test fun dolbyVisionCountsOnlyOnAScreenThatShowsIt() {
        val video = decoder(MimeTypes.VIDEO_DOLBY_VISION, CodecProfileLevel.DolbyVisionProfileDvheSt, CodecProfileLevel.DolbyVisionProfileDvheStn,
            CodecProfileLevel.DolbyVisionProfileDvav110, takes = upTo(3840, 2160, 60.0)).support(tv = true) +
            decoder(MimeTypes.VIDEO_H265, CodecProfileLevel.HEVCProfileMain10, takes = upTo(3840, 2160, 60.0)).support(tv = true)
        assertEquals(listOf("hevc" to listOf<Byte>(5, 8), "av1" to listOf<Byte>(10), "hevc" to emptyList()),
            video.map { it.codec to it.dolbyVision.toList() })

        val full = filmDevice(facts(video, setOf(HdrCapabilities.HDR_TYPE_DOLBY_VISION, HdrCapabilities.HDR_TYPE_HDR10))).players.single()
        assertEquals(listOf(FilmHdr.HDR10, FilmHdr.DOLBY_VISION), full.hdr)
        assertEquals(listOf(FilmHdr.HDR10_PLUS, FilmHdr.HLG), full.toneMaps)
        assertEquals(3, full.video.size)
        val without = filmDevice(facts(video, setOf(HdrCapabilities.HDR_TYPE_HDR10))).players.single()
        assertEquals(listOf(FilmHdr.HDR10), without.hdr)
        assertEquals(listOf(emptyList<Byte>()), without.video.map { it.dolbyVision.toList() })
    }

    @Test fun soundIsAsWideAsWhatHearsIt() {
        val video = decoder(MimeTypes.VIDEO_H264, takes = upTo(1920, 1080, 60.0)).support(tv = true)
        fun channels(passthrough: Set<String>, channels: Int) = filmDevice(facts(video, passthrough = passthrough, channels = channels)).audioChannels.toInt()
        assertEquals(2, channels(emptySet(), 2))
        assertEquals(6, channels(setOf("ac3"), 2))
        assertEquals("The server makes no DTS", 2, channels(setOf("dts"), 2))
        assertEquals(8, channels(emptySet(), 8))
        val player = filmDevice(facts(video, passthrough = setOf("ac3"))).players.single()
        assertEquals(listOf("ac3"), player.audio.filter { it.passthrough }.map { it.codec })
        assertEquals(listOf("h264"), player.stream!!.video)
    }

    @Test fun aPhoneHeldUprightHasAScreenLikeAnyOther() {
        val screen = filmDevice(facts(emptyList())).screen
        assertEquals(2400 to 1080, screen.width.toInt() to screen.height.toInt())
    }
}
