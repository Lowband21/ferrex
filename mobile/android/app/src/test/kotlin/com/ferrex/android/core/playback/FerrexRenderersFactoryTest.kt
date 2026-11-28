@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.exoplayer.BaseRenderer
import androidx.media3.exoplayer.Renderer
import androidx.media3.exoplayer.RendererCapabilities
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
        val gated = softwareGated(platform) { softwareMime }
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
}
