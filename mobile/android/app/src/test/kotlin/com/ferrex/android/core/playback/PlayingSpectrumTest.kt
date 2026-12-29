@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import android.app.Application
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.exoplayer.audio.AudioSink
import java.lang.reflect.Proxy
import java.nio.ByteBuffer
import java.nio.ByteOrder
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class PlayingSpectrumTest {
    @Test fun capturesOnceOnShortWritesAndUsesTheSpeakerClock() {
        val meter = PlayingSpectrum()
        var audible = 0L
        var accepts = false
        val downstream = Proxy.newProxyInstance(AudioSink::class.java.classLoader, arrayOf(AudioSink::class.java)) { _, method, _ ->
            when (method.name) {
                "getCurrentPositionUs" -> audible
                "handleBuffer" -> accepts
                else -> null
            }
        } as AudioSink
        val sink = meter.observe(downstream)
        val format = Format.Builder().setSampleMimeType(MimeTypes.AUDIO_RAW).setChannelCount(2)
            .setPcmEncoding(C.ENCODING_PCM_16BIT).setSampleRate(48000).build()
        sink.configure(format, 0, null)
        val pcm = ByteBuffer.allocateDirect(8196).order(ByteOrder.nativeOrder())
        pcm.position(4)
        repeat(1024) { pcm.putShort(16384).putShort(0) }
        repeat(1024) { pcm.putShort(0).putShort(-16384) }
        pcm.position(4)
        meter.display(true)
        assertFalse(sink.handleBuffer(pcm, 0L, 1))
        assertEquals(4, pcm.position())
        accepts = true
        assertTrue(sink.handleBuffer(pcm, 0L, 1))
        assertEquals(4, pcm.position())
        sink.getCurrentPositionUs(false)
        assertNull(meter.window())
        audible = 30_000
        sink.getCurrentPositionUs(false)
        assertEquals(0.25f, meter.window()!!.first.first())
        audible = 50_000
        sink.getCurrentPositionUs(false)
        assertEquals(-0.25f, meter.window()!!.first.first())
        sink.flush()
        sink.getCurrentPositionUs(false)
        assertNull(meter.window())
        meter.display(false)
        assertTrue(sink.handleBuffer(pcm, 0L, 1))
        assertNull(meter.window())
    }
}
